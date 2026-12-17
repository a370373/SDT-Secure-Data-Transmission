use sdt_protocol::Packet;
use sdt_transport::Transport;
use sdt_transport_optical::{OpticalTransport, SimulatedOpticalIo};

use sdt_transfer_optical::OpticalPacketCodec;

#[test]
fn encrypted_packet_survives_optical_transport() {
    let key = [7u8; 32];
    let transfer_id = [9u8; 16];

    let sender_codec = OpticalPacketCodec::new(key, transfer_id);

    let receiver_codec = OpticalPacketCodec::new(key, transfer_id);

    let packet = Packet::new(42, b"SDT full Optical pipeline test".to_vec()).unwrap();

    // 1. Protocol Packet -> AEAD envelope
    let encrypted_frame = sender_codec.seal(&packet).unwrap();

    // 2. Create a simulated bidirectional Optical channel
    let (sender_io, receiver_io) = SimulatedOpticalIo::pair();

    let mut sender = OpticalTransport::new(sender_io);

    let mut receiver = OpticalTransport::new(receiver_io);

    // 3. Optical framing + Manchester encoding
    sender.send_frame(&encrypted_frame).unwrap();

    // 4. Manchester decoding + Optical frame recovery
    let received_frame = receiver.receive_frame().unwrap();

    // 5. AEAD authentication + Protocol Packet decoding
    let received_packet = receiver_codec.open(&received_frame).unwrap();

    assert_eq!(received_packet.sequence, packet.sequence);
    assert_eq!(received_packet.payload, packet.payload);
}
