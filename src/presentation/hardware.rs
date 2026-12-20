use crate::ai_runtime::system_hardware::{SystemAdapter, SystemHardware};
use std::collections::BTreeSet;

pub struct HardwareDeviceView {
    pub name: String,
    pub vendor: &'static str,
    pub cuda: String,
    pub capability: String,
    pub memory: String,
}

pub struct HardwareView {
    pub devices: Vec<HardwareDeviceView>,
    pub errors: Vec<String>,
}

pub struct HardwarePresenter;

impl HardwarePresenter {
    pub fn present(inventory: SystemHardware) -> HardwareView {
        let mut physical_devices: Vec<Vec<&SystemAdapter>> = Vec::new();
        for adapter in &inventory.adapters {
            match physical_devices.iter_mut().find(|group| {
                group
                    .iter()
                    .any(|existing| same_physical_device(existing, adapter))
            }) {
                Some(group) => group.push(adapter),
                None => physical_devices.push(vec![adapter]),
            }
        }
        HardwareView {
            devices: physical_devices
                .into_iter()
                .map(|group| device_view(&group))
                .collect(),
            errors: inventory.errors,
        }
    }
}

fn same_physical_device(left: &SystemAdapter, right: &SystemAdapter) -> bool {
    if left.vendor_id != right.vendor_id || left.device_id != right.device_id {
        return false;
    }
    if let (Some(left_key), Some(right_key)) =
        (&left.physical_device_key, &right.physical_device_key)
    {
        return left_key == right_key;
    }
    (left.luid != [0; 8] && left.luid == right.luid)
        || (left.pci_address.is_some() && left.pci_address == right.pci_address)
}

fn device_view(group: &[&SystemAdapter]) -> HardwareDeviceView {
    let adapter = group[0];
    let cuda: BTreeSet<_> = group
        .iter()
        .filter_map(|adapter| adapter.cuda.as_ref().map(|cuda| cuda.ordinal))
        .collect();
    let capabilities: BTreeSet<_> = group
        .iter()
        .filter_map(|adapter| adapter.cuda.as_ref().map(|cuda| (cuda.major, cuda.minor)))
        .collect();
    let memory = group
        .iter()
        .map(|adapter| adapter.dedicated_memory_bytes)
        .max()
        .unwrap_or_default();
    HardwareDeviceView {
        name: adapter.name.clone(),
        vendor: match adapter.vendor_id {
            0x10de => "NVIDIA",
            0x1002 => "AMD",
            0x8086 => "Intel",
            _ => "Unknown",
        },
        cuda: cuda
            .into_iter()
            .map(|ordinal| format!("cuda:{ordinal}"))
            .collect::<Vec<_>>()
            .join(", "),
        capability: capabilities
            .into_iter()
            .map(|(major, minor)| format!("SM {major}.{minor}"))
            .collect::<Vec<_>>()
            .join(", "),
        memory: format!("{:.1} GiB", memory as f64 / 1073741824.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_runtime::system_hardware::{CudaDevice, PciAddress};

    #[test]
    fn hardware_view_groups_positive_physical_identities_and_keeps_other_cards() {
        let adapter = SystemAdapter {
            name: "NVIDIA GPU".into(),
            vendor_id: 0x10de,
            device_id: 0x2d04,
            dedicated_memory_bytes: 16 * 1024 * 1024 * 1024,
            luid: [1; 8],
            pci_address: Some(PciAddress {
                domain: 0,
                bus: 9,
                device: 0,
                function: 0,
            }),
            physical_device_key: Some("first-device".into()),
            cuda: Some(CudaDevice {
                ordinal: 0,
                major: 12,
                minor: 0,
            }),
        };
        let mut indirect = adapter.clone();
        indirect.luid = [2; 8];
        indirect.pci_address = None;
        indirect.cuda = None;
        let mut second_card = adapter.clone();
        second_card.physical_device_key = Some("second-device".into());
        second_card.luid = [3; 8];
        second_card.pci_address = Some(PciAddress {
            domain: 0,
            bus: 10,
            device: 0,
            function: 0,
        });
        second_card.cuda.as_mut().unwrap().ordinal = 1;
        let mut unknown = indirect.clone();
        unknown.luid = [4; 8];
        unknown.physical_device_key = None;
        let view = HardwarePresenter::present(SystemHardware {
            adapters: vec![indirect, second_card, adapter, unknown],
            errors: vec![],
        });
        assert_eq!(view.devices.len(), 3);
        assert_eq!(view.devices[0].cuda, "cuda:0");
        assert_eq!(view.devices[0].capability, "SM 12.0");
        assert_eq!(view.devices[0].memory, "16.0 GiB");
        assert_eq!(view.devices[1].cuda, "cuda:1");
        assert!(view.devices[2].cuda.is_empty());
    }
}
