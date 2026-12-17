//! Extensible, typed hardware capability storage.

use crate::HardwareCapabilityId;
use std::any::Any;
use std::collections::HashMap;

/// Stores provider-defined capability interfaces.
///
/// A capability may be any `'static` Rust type, including a boxed
/// trait object defined by an external crate.
///
/// The hardware core does not need to know the concrete capability type.
#[derive(Default)]
pub struct HardwareCapabilityStore {
    entries: HashMap<HardwareCapabilityId, Box<dyn Any>>,
}

impl HardwareCapabilityStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or replace a capability implementation.
    pub fn insert<T: Any>(&mut self, id: HardwareCapabilityId, capability: T) {
        self.entries.insert(id, Box::new(capability));
    }

    /// Check whether a capability identifier is present.
    pub fn contains(&self, id: &HardwareCapabilityId) -> bool {
        self.entries.contains_key(id)
    }

    /// Access a capability implementation by identifier and concrete type.
    ///
    /// Returns `None` if the identifier is absent or the stored type differs.
    pub fn get<T: Any>(&self, id: &HardwareCapabilityId) -> Option<&T> {
        self.entries.get(id)?.downcast_ref::<T>()
    }

    /// Mutably access a capability implementation.
    pub fn get_mut<T: Any>(&mut self, id: &HardwareCapabilityId) -> Option<&mut T> {
        self.entries.get_mut(id)?.downcast_mut::<T>()
    }

    /// Remove a capability and return it when its concrete type matches.
    pub fn remove<T: Any>(&mut self, id: &HardwareCapabilityId) -> Option<T> {
        // Check the concrete type before removing the entry.
        // A type mismatch must never destroy the stored capability.
        if !self.entries.get(id)?.is::<T>() {
            return None;
        }

        self.entries
            .remove(id)?
            .downcast::<T>()
            .ok()
            .map(|value| *value)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    struct TestCapability {
        value: u32,
    }

    #[test]
    fn stores_and_retrieves_typed_capabilities() {
        let id = HardwareCapabilityId::new("test.capability");
        let mut store = HardwareCapabilityStore::new();

        store.insert(id.clone(), TestCapability { value: 42 });

        assert!(store.contains(&id));
        assert_eq!(store.get::<TestCapability>(&id).unwrap().value, 42);
    }

    #[test]
    fn supports_mutable_access() {
        let id = HardwareCapabilityId::new("test.mutable");
        let mut store = HardwareCapabilityStore::new();

        store.insert(id.clone(), TestCapability { value: 10 });
        store.get_mut::<TestCapability>(&id).unwrap().value = 20;

        assert_eq!(store.get::<TestCapability>(&id).unwrap().value, 20);
    }

    #[test]
    fn rejects_wrong_concrete_type() {
        let id = HardwareCapabilityId::new("test.type-check");
        let mut store = HardwareCapabilityStore::new();

        store.insert(id.clone(), TestCapability { value: 42 });

        assert!(store.get::<String>(&id).is_none());
    }

    #[test]
    fn wrong_type_removal_preserves_capability() {
        let id = HardwareCapabilityId::new("test.remove-type-check");
        let mut store = HardwareCapabilityStore::new();

        store.insert(id.clone(), TestCapability { value: 99 });

        assert!(store.remove::<String>(&id).is_none());
        assert!(store.contains(&id));
        assert_eq!(store.get::<TestCapability>(&id).unwrap().value, 99);
    }

    trait TemperatureSensor {
        fn read_celsius(&mut self) -> f32;
    }

    struct MockTemperatureSensor {
        temperature: f32,
    }

    impl TemperatureSensor for MockTemperatureSensor {
        fn read_celsius(&mut self) -> f32 {
            self.temperature
        }
    }

    #[test]
    fn stores_and_uses_external_trait_object() {
        let id = HardwareCapabilityId::new("sensor.temperature");
        let mut store = HardwareCapabilityStore::new();

        let sensor: Box<dyn TemperatureSensor> =
            Box::new(MockTemperatureSensor { temperature: 26.5 });

        store.insert(id.clone(), sensor);

        let sensor = store
            .get_mut::<Box<dyn TemperatureSensor>>(&id)
            .expect("temperature sensor capability should exist");

        assert_eq!(sensor.as_mut().read_celsius(), 26.5);
    }

    #[test]
    fn removes_capability() {
        let id = HardwareCapabilityId::new("test.remove");
        let mut store = HardwareCapabilityStore::new();

        store.insert(id.clone(), TestCapability { value: 7 });

        let removed = store.remove::<TestCapability>(&id).unwrap();

        assert_eq!(removed.value, 7);
        assert!(!store.contains(&id));
    }
}
