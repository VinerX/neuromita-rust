use crate::ai_runtime::system_hardware::{PciAddress, SystemAdapter, SystemHardware};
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
        let mut physical_devices: Vec<(Option<DeviceId>, Vec<&SystemAdapter>)> = Vec::new();
        for adapter in &inventory.adapters {
            let id = physical_id(adapter, &inventory.adapters)
                .map(|key| (adapter.vendor_id, adapter.device_id, key));
            match physical_devices
                .iter_mut()
                .find(|(existing, _)| id.is_some() && *existing == id)
            {
                Some((_, group)) => group.push(adapter),
                None => physical_devices.push((id, vec![adapter])),
            }
        }
        HardwareView {
            devices: physical_devices
                .into_iter()
                .map(|(_, group)| device_view(&group))
                .collect(),
            errors: inventory.errors,
        }
    }
}

#[derive(PartialEq, Eq)]
enum PhysicalId<'a> {
    Pnp(&'a str),
    Pci(PciAddress),
    Luid([u8; 8]),
}

type DeviceId<'a> = (u32, u32, PhysicalId<'a>);

// Resolve against the whole snapshot before grouping. A partial record must
// never join two different PnP keys just because it matches both PCI addresses.
fn physical_id<'a>(
    adapter: &'a SystemAdapter,
    adapters: &'a [SystemAdapter],
) -> Option<PhysicalId<'a>> {
    let model = (adapter.vendor_id, adapter.device_id);
    if let Some(key) = adapter.physical_device_key.as_deref() {
        return Some(PhysicalId::Pnp(key));
    }

    let peers = adapters
        .iter()
        .filter(|a| (a.vendor_id, a.device_id) == model);
    let same_luid = peers
        .clone()
        .filter(|a| adapter.luid != [0; 8] && a.luid == adapter.luid);
    let mut keys = same_luid
        .clone()
        .filter_map(|a| a.physical_device_key.as_deref());
    if let Some(key) = keys.next() {
        return keys
            .all(|other| other == key)
            .then_some(PhysicalId::Pnp(key));
    }

    let mut addresses = same_luid.filter_map(|a| a.pci_address);
    let Some(address) = adapter.pci_address.or_else(|| addresses.next()) else {
        return (adapter.luid != [0; 8]).then_some(PhysicalId::Luid(adapter.luid));
    };
    if addresses.any(|other| other != address) {
        return None;
    }
    let at_address = peers.filter(|a| a.pci_address == Some(address));
    let mut ordinals = at_address
        .clone()
        .filter_map(|a| a.cuda.as_ref().map(|cuda| cuda.ordinal));
    if let Some(first) = ordinals.next()
        && ordinals.any(|other| other != first)
    {
        return (adapter.luid != [0; 8]).then_some(PhysicalId::Luid(adapter.luid));
    }
    let mut keys = at_address.filter_map(|a| a.physical_device_key.as_deref());
    match keys.next() {
        Some(key) if keys.all(|other| other == key) => Some(PhysicalId::Pnp(key)),
        Some(_) => None,
        None => Some(PhysicalId::Pci(address)),
    }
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
    use crate::ai_runtime::system_hardware::CudaDevice;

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

    fn card(bus: u8, ordinal: i32) -> SystemAdapter {
        SystemAdapter {
            name: "NVIDIA GeForce RTX 5060 Ti".into(),
            vendor_id: 0x10de,
            device_id: 0x2d04,
            dedicated_memory_bytes: 16_831_741_952,
            luid: [bus; 8],
            pci_address: Some(PciAddress {
                domain: 0,
                bus,
                device: 0,
                function: 0,
            }),
            physical_device_key: Some(format!("physical-{bus}")),
            cuda: Some(CudaDevice {
                ordinal,
                major: 12,
                minor: 0,
            }),
        }
    }

    fn indirect(card: &SystemAdapter, luid: u8) -> SystemAdapter {
        SystemAdapter {
            luid: [luid; 8],
            cuda: None,
            pci_address: None,
            ..card.clone()
        }
    }

    fn present(adapters: Vec<SystemAdapter>) -> Vec<HardwareDeviceView> {
        HardwarePresenter::present(SystemHardware {
            adapters,
            errors: vec![],
        })
        .devices
    }

    #[test]
    fn two_identical_cards_keep_their_own_cuda_ids_with_interleaved_aliases() {
        let first = card(9, 1);
        let second = card(10, 0);
        let mut adapters = vec![
            indirect(&first, 11),
            second.clone(),
            indirect(&second, 12),
            first,
        ];
        for _ in 0..adapters.len() {
            let devices = present(adapters.clone());
            assert_eq!(devices.len(), 2);
            let expected = if adapters[0].physical_device_key.as_deref() == Some("physical-9") {
                ["cuda:1", "cuda:0"]
            } else {
                ["cuda:0", "cuda:1"]
            };
            for (device, expected) in devices.iter().zip(expected) {
                assert_eq!(device.cuda, expected);
                assert_eq!(device.capability, "SM 12.0");
                assert_eq!(device.memory, "15.7 GiB");
            }
            adapters.rotate_left(1);
        }
    }

    #[test]
    fn incomplete_alias_cannot_bridge_distinct_physical_keys() {
        let first = card(9, 0);
        let mut second = card(10, 1);
        // D3DKMT reports bus/device/function without the PCI domain.
        second.pci_address = first.pci_address;
        let mut alias = first.clone();
        alias.physical_device_key = None;
        alias.cuda = None;
        for mut adapters in [
            vec![alias.clone(), first.clone(), second.clone()],
            vec![alias, second, first],
        ] {
            for _ in 0..adapters.len() {
                let devices = present(adapters.clone());
                let mut ids: Vec<_> = devices.iter().map(|d| d.cuda.as_str()).collect();
                ids.sort_unstable();
                assert_eq!(ids, ["cuda:0", "cuda:1"]);
                adapters.rotate_left(1);
            }
        }
    }

    #[test]
    fn missing_key_and_address_resolve_through_a_unique_luid_in_any_order() {
        let first = card(9, 0);
        let mut by_bus = indirect(&first, 11);
        by_bus.pci_address = first.pci_address;
        by_bus.physical_device_key = None;
        let by_luid = indirect(&by_bus, 11);
        let mut adapters = vec![first, by_luid, by_bus];
        for _ in 0..adapters.len() {
            let devices = present(adapters.clone());
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].cuda, "cuda:0");
            adapters.rotate_left(1);
        }
    }

    #[test]
    fn ambiguous_pci_and_absent_identifiers_do_not_guess_a_device() {
        let first = card(9, 0);
        let mut second = card(10, 1);
        second.pci_address = first.pci_address;
        let mut ambiguous = indirect(&first, 13);
        ambiguous.pci_address = first.pci_address;
        ambiguous.physical_device_key = None;
        let unknown = indirect(&ambiguous, 0);
        let devices = present(vec![first, ambiguous, second, unknown.clone(), unknown]);
        assert_eq!(devices.len(), 5);
        assert_eq!(devices[0].cuda, "cuda:0");
        assert_eq!(devices[2].cuda, "cuda:1");
    }

    #[test]
    fn pci_fallback_groups_aliases_but_distinguishes_identical_cards_without_pnp() {
        let mut first = card(9, 1);
        let mut second = card(10, 0);
        first.physical_device_key = None;
        second.physical_device_key = None;
        let mut alias = first.clone();
        alias.luid = [11; 8];
        alias.cuda = None;
        let devices = present(vec![alias, second, first]);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].cuda, "cuda:1");
        assert_eq!(devices[1].cuda, "cuda:0");
    }

    #[test]
    fn pci_collision_without_pnp_cannot_merge_different_cuda_devices() {
        let mut first = card(9, 0);
        let mut second = card(10, 1);
        first.physical_device_key = None;
        second.physical_device_key = None;
        second.pci_address = first.pci_address;
        let alias = indirect(&second, 10);
        let devices = present(vec![first, alias, second]);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].cuda, "cuda:0");
        assert_eq!(devices[1].cuda, "cuda:1");
    }
}
