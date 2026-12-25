//! AI Engine observes the existing desktop owners; only UI request state lives here.
use super::state::{Connection, State};
use crate::desktop_common::contracts::{Command, NativeCommand};
use neuromita::{
    ai_runtime::{
        AiService,
        runtime_status::{RuntimeSnapshot, ServiceRuntimeStatus},
    },
    presentation::hardware::HardwareView,
};

pub(super) use super::features::engine::Maintenance;
use super::{
    features::engine::Cleanup,
    settings_state::Tab,
    shell_route::{Mount, MountLease, SectionLease},
    state::Page,
};
use neuromita::settings::SettingsArea;

#[derive(Default)]
pub(super) struct EngineUi {
    pub hardware: Option<HardwareView>,
    pub refreshing: bool,
    pub hardware_error: Option<String>,
    pub runtime_observed: bool,
    pub runtime_status: RuntimeSnapshot,
    pub cleanup: Cleanup,
}
impl EngineUi {
    pub(super) fn observe_runtime(&mut self, snapshot: RuntimeSnapshot) -> bool {
        if self.runtime_observed && self.runtime_status == snapshot {
            return false;
        }
        self.runtime_status = snapshot;
        self.runtime_observed = true;
        true
    }
    pub(super) fn service(&self, service: AiService) -> &ServiceRuntimeStatus {
        static STOPPED: std::sync::LazyLock<ServiceRuntimeStatus> =
            std::sync::LazyLock::new(ServiceRuntimeStatus::default);
        self.runtime_status
            .services
            .get(&service)
            .unwrap_or(&STOPPED)
    }

    pub fn observe_hardware(&mut self, snapshot: HardwareView) -> bool {
        let unchanged = self.hardware.as_ref().is_some_and(|old| {
            old.errors == snapshot.errors
                && old.devices.len() == snapshot.devices.len()
                && old.devices.iter().zip(&snapshot.devices).all(|(a, b)| {
                    a.name == b.name
                        && a.vendor == b.vendor
                        && a.cuda == b.cuda
                        && a.capability == b.capability
                        && a.memory == b.memory
                })
        });
        if unchanged && !self.refreshing && self.hardware_error.is_none() {
            return false;
        }
        self.hardware = Some(snapshot);
        self.refreshing = false;
        self.hardware_error = None;
        true
    }
    pub fn close_confirmation(&mut self) {
        self.cleanup.close_confirmation();
    }
    pub fn interrupted(&mut self, error: &str) {
        if self.refreshing {
            self.hardware_error = Some(error.into());
        }
        self.refreshing = false;
        self.runtime_observed = false;
        self.cleanup.interrupted(error);
    }
}
#[derive(Clone, Copy)]
pub(super) struct EngineBinding {
    mount: MountLease,
    cleanup: Option<SectionLease>,
    generation: u64,
}

#[derive(Clone, Copy)]
pub(super) enum EngineIntent {
    Refresh,
    OpenHub,
    Review,
    Confirm,
    Cancel,
}

#[derive(PartialEq, Eq)]
pub(super) struct EngineCatalogRead {
    pub loaded: bool,
    pub backends: std::collections::BTreeMap<&'static str, bool>,
    pub discovery_error: bool,
    pub error: Option<String>,
    pub busy: bool,
}

pub(super) struct EngineRead<'a> {
    pub binding: Option<EngineBinding>,
    pub live: bool,
    pub detecting: bool,
    pub stale: bool,
    pub hardware: Option<&'a HardwareView>,
    pub hardware_error: Option<&'a str>,
    pub refreshing: bool,
    pub catalog: EngineCatalogRead,
    pub maintenance: &'a Maintenance,
    pub can_clean: bool,
    pub runtime: Option<&'a RuntimeSnapshot>,
}

impl State {
    pub fn engine_live(&self) -> bool {
        !self.preview && matches!(self.connection, Connection::Connected(_))
    }

    pub(super) fn engine_binding(&self) -> Option<EngineBinding> {
        let mount = self.mount_lease(Mount::Settings(Tab::Section(SettingsArea::AiEngine)))?;
        Some(EngineBinding {
            mount,
            cleanup: self
                .settings_section_read("engine-maintenance", true)
                .binding,
            generation: self.engine_ui.cleanup.generation(),
        })
    }

    pub(super) fn engine_catalog_read(&self) -> EngineCatalogRead {
        let catalog = self.model_catalog();
        let loaded = catalog.loaded();
        EngineCatalogRead {
            loaded,
            backends: if loaded {
                catalog.available_backends()
            } else {
                Default::default()
            },
            discovery_error: loaded && catalog.discovery_errors() > 0,
            error: self.hub.error.clone(),
            busy: self.hub.busy(),
        }
    }

    pub(super) fn engine_read(&self) -> EngineRead<'_> {
        let ui = &self.engine_ui;
        let live = self.engine_live();
        EngineRead {
            binding: self.engine_binding(),
            live,
            detecting: ui.refreshing
                || (ui.hardware.is_none()
                    && matches!(
                        self.connection,
                        Connection::Connecting | Connection::Connected(_)
                    )),
            stale: !self.preview && !live,
            hardware: ui.hardware.as_ref(),
            hardware_error: ui.hardware_error.as_deref(),
            refreshing: ui.refreshing,
            catalog: self.engine_catalog_read(),
            maintenance: ui.cleanup.phase(),
            can_clean: self.engine_can_clean(),
            runtime: ui.runtime_observed.then_some(&ui.runtime_status),
        }
    }

    pub(super) fn engine_intent(&mut self, binding: Option<EngineBinding>, intent: EngineIntent) {
        let Some(binding) = binding.filter(|b| self.admits_mount(b.mount)) else {
            return;
        };
        match intent {
            EngineIntent::Refresh => self.engine_refresh(),
            EngineIntent::OpenHub => self.navigate(Page::AiHub),
            _ => {
                if !binding
                    .cleanup
                    .is_some_and(|lease| lease.open && self.admits_section(lease))
                {
                    return;
                }
                match intent {
                    EngineIntent::Review if self.engine_can_clean() => {
                        self.engine_ui.cleanup.review(binding.generation);
                    }
                    EngineIntent::Cancel => {
                        self.engine_ui.cleanup.cancel(binding.generation);
                    }
                    EngineIntent::Confirm
                        if self.engine_can_clean()
                            && self.engine_ui.cleanup.can_submit(binding.generation) =>
                    {
                        let ticket = uuid::Uuid::new_v4();
                        let result = if self
                            .dispatch(Command::Native(NativeCommand::CleanupNativeRuntime(ticket)))
                        {
                            Ok(())
                        } else {
                            Err(self.error.take().unwrap_or_default())
                        };
                        self.engine_ui
                            .cleanup
                            .submitted(binding.generation, ticket, result);
                    }
                    _ => {}
                }
            }
        }
    }

    fn engine_refresh(&mut self) {
        if !self.engine_live() || self.engine_ui.refreshing || self.engine_ui.hardware.is_none() {
            return;
        }
        self.engine_ui.hardware_error = None;
        if self.dispatch(Command::RefreshHardware) {
            self.engine_ui.refreshing = true;
        } else {
            self.engine_ui.hardware_error = self.error.take();
        }
    }

    pub(super) fn engine_can_clean(&self) -> bool {
        self.engine_live() && !self.hub.busy() && !self.engine_ui.cleanup.running()
    }
}

pub(super) fn preview_hardware() -> HardwareView {
    use neuromita::{
        ai_runtime::system_hardware::{CudaDevice, SystemAdapter, SystemHardware},
        presentation::hardware::HardwarePresenter,
    };
    HardwarePresenter::present(SystemHardware {
        adapters: vec![SystemAdapter {
            name: "NVIDIA GeForce RTX 4060 (Preview)".into(),
            vendor_id: 0x10de,
            device_id: 0,
            dedicated_memory_bytes: 8 * 1024 * 1024 * 1024,
            luid: [0; 8],
            pci_address: None,
            physical_device_key: None,
            cuda: Some(CudaDevice {
                ordinal: 0,
                major: 8,
                minor: 9,
            }),
        }],
        errors: Vec::new(),
    })
}
