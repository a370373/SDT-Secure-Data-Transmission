use sdt_hardware::{HardwareManager, ProviderId};
use sdt_hardware_provider_android::{
    ANDROID_PROVIDER_ID, AndroidHardwareProvider, TermuxUsbBackend,
};

#[test]
fn termux_usb_backend_registers_and_discovers_through_hardware_manager() {
    let backend =
        TermuxUsbBackend::new().expect("Termux USB backend initialization should succeed");

    let provider = AndroidHardwareProvider::new(backend);

    let mut manager = HardwareManager::new();

    manager
        .register(provider)
        .expect("Android provider registration should succeed");

    assert_eq!(manager.provider_count(), 1);

    let report = manager.discover();

    let provider_id = ProviderId::new(ANDROID_PROVIDER_ID);
    let result = report
        .provider_result(&provider_id)
        .expect("Android provider should have a discovery result");

    assert!(
        result.is_success(),
        "Android discovery failed: {:?}",
        result.error
    );

    assert!(
        report.is_complete(),
        "Discovery report contains errors: {:?}",
        report.errors
    );

    println!("Android Provider: {ANDROID_PROVIDER_ID}");
    println!("Discovered USB devices: {}", report.devices.len());

    for device in &report.devices {
        println!("  {} ({})", device.name, device.id);
    }
}
