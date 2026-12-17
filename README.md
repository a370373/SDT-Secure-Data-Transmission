## 🔐 SDT — Secure Data Transmission

可靠檔案傳輸系統

A Modular, Secure and Transport-Independent File Transfer System Built with Rust.

SDT（Secure Data Transmission）是一套以 Rust 建構的模組化檔案傳輸系統，結合安全傳輸、可靠傳輸、可見光通訊與跨平台硬體抽象。

# 專案的核心設計理念是：

«傳輸核心不依賴傳輸媒介，傳輸媒介不依賴特定硬體平台，硬體 Driver 不依賴上層應用程式。»

SDT 並不是單純將檔案透過 TCP 傳送，也不是只實作一個雷射通訊程式，而是建立一套能夠整合不同 Transport、Adapter、Hardware Provider 與 Driver 的傳輸架構。

目前已實作：

- 🦀 Rust Modular Workspace。
- 📦 Chunk-based File Transfer。
- 🔄 共用 Transfer Engine。
- 🌐 TCP Transport 與 TCP Transfer Channel。
- 💡 Optical Transport 與 Optical Transfer Pipeline。
- 🔐 ChaCha20-Poly1305 AEAD。
- 🔑 PSK 與 HKDF-SHA256 金鑰衍生。
- 🤝 Session Handshake 與 Replay Protection。
- 🔌 Platform-independent Hardware Core。
- 📱 Android / Termux USB Provider。
- 🔧 CP2102 USB-to-UART Driver。
- 🔗 Optical Hardware Adapter。
- 🖥️ CLI 檔案傳輸介面。

---

## 📑 Table of Contents

1. Project Overview
2. Architecture Philosophy
3. System Architecture
4. Workspace Structure
5. Core Data Processing
6. Protocol Architecture
7. Cryptography & Security
8. Session Management
9. Transport Abstraction
10. TCP Transport & Adapter
11. Optical Transport & Adapter
12. Transfer Engine
13. Hardware Abstraction
14. USB Provider Architecture
15. CP2102 Driver
16. Android USB Bridge
17. CLI Application
18. Scripts & Configuration
19. Testing
20. Development Status
21. Future Expansion
22. Project Scope
23. Build & Development

---

## 1. 🌐 Project Overview

SDT 的目標是建立一套可擴充的檔案傳輸系統。

傳統檔案傳輸程式通常會將資料處理、傳輸協定、網路連線與硬體操作整合在一起。

這種方式雖然容易開始，但當系統需要支援新的傳輸媒介或硬體平台時，往往必須修改大量既有程式碼。

SDT 採取不同的設計：

                 Application
                      │
                      ▼
                 Transfer Engine
                      │
                      ▼
               Transfer Channel
                      │
                      ▼
                  Transport
                      │
                      ▼
                 Adapter / I/O
                      │
                      ▼
                Hardware Provider
                      │
                      ▼
                   Driver
                      │
                      ▼
                 Physical Device

各層只負責自己的工作。

例如：

- TCP 不需要知道 CP2102 的存在。
- CP2102 Driver 不需要知道檔案如何切塊。
- Hardware Provider 不需要理解 Transfer ID。
- Transfer Engine 不需要知道資料是透過網路還是光線傳輸。

這使 SDT 能在不重新設計傳輸核心的情況下，擴充不同傳輸方式。

---

## 2. 🧩 Architecture Philosophy

SDT 的架構建立在幾個原則上。

2.1 Transport Independence

傳輸核心不直接依賴 TCP、USB 或 Optical。

不同 Transport 透過統一介面提供資料傳輸能力。

2.2 Separation of Responsibilities

每個 Crate 都有明確的職責。

例如：

Layer| Responsibility
Core| 檔案與資料處理
Protocol| 傳輸控制訊息
Crypto| 加密與金鑰衍生
Session| 工作階段管理
Transport| 通訊媒介抽象
Adapter| 不同介面之間的整合
Hardware| 硬體裝置抽象
Provider| 平台硬體存取
Driver| 特定硬體控制
CLI| 使用者操作入口

2.3 Platform Independence

硬體核心不綁定 Android。

Android、Linux、macOS、Windows 可以各自提供不同的 Hardware Provider，而上層硬體管理 API 保持一致。

2.4 Extensibility

新增傳輸方式時，盡可能透過實作對應的 Transport、Channel 或 Adapter 介面完成，而不是修改整個 Transfer Engine。

---

## 3. 🏗️ System Architecture

                         SDT
                          │
                          ▼
                    ┌───────────┐
                    │  sdt-cli  │
                    └─────┬─────┘
                          │
                          ▼
                  ┌───────────────┐
                  │ Transfer Layer│
                  │               │
                  │ TransferEngine│
                  └───────┬───────┘
                          │
                          ▼
                  TransferChannel
                          │
             ┌────────────┴────────────┐
             │                         │
             ▼                         ▼
      TCP Transfer Channel      Optical Transfer
             │                         │
             ▼                         ▼
       TCP Transport             Optical Transport
             │                         │
             ▼                         ▼
        Network                  Optical Adapter
                                       │
                                       ▼
                                Hardware Core
                                       │
                                       ▼
                                USB Provider
                                       │
                                       ▼
                                 CP2102 Driver
                                       │
                                       ▼
                                 USB-to-UART
                                       │
                                       ▼
                                 Optical Device

這裡有一個重要的區別：

TCP Adapter 與 Optical Adapter 不負責相同的事情。

TCP 端主要負責將網路通道整合到共用 Transfer Engine。

Optical Adapter 則負責將通用硬體 I/O 與光通訊 Transport 接起來。

兩者都在解耦架構中扮演介接角色，但不需要強行設計成完全相同的實作。

---

## 4. 📦 Workspace Structure

SDT 使用 Cargo Workspace 管理獨立 Crate。
```
SDT-Secure-Data-Transmission/
│
├── Cargo.toml
├── Cargo.lock
├── .gitignore
│
├── crates/
│   │
│   ├── sdt-core/
│   ├── sdt-protocol/
│   ├── sdt-crypto/
│   ├── sdt-encoding/
│   ├── sdt-session/
│   │
│   ├── sdt-transport/
│   ├── sdt-transport-tcp/
│   ├── sdt-transport-optical/
│   │
│   ├── sdt-transfer/
│   ├── sdt-transfer-optical/
│   │
│   ├── sdt-adapter-optical/
│   │
│   ├── sdt-hardware/
│   ├── sdt-driver-cp2102/
│   ├── sdt-hardware-provider-android/
│   │
│   ├── sdt-usb-bridge-protocol/
│   ├── sdt-usb-bridge/
│   │
│   └── sdt-cli/
│
├── scripts/
│   ├── sdt-psk.sh
│   └── sdt-android.sh
│
└── README.md
```
以下說明各 Crate 的實際職責。

4.1 Core

Crate| 說明
"sdt-core"| 檔案傳輸核心、Chunk、Hash、Metadata、Reassembly、Sender、Receiver、Retry
"sdt-protocol"| 傳輸控制訊息與 Protocol 定義
"sdt-crypto"| 加密、解密與密碼學相關功能
"sdt-encoding"| 資料編碼與解碼
"sdt-session"| Session Coordinator、Handshake、Replay Protection

4.2 Transport & Transfer

Crate| 說明
"sdt-transport"| 通用 Transport 抽象
"sdt-transport-tcp"| TCP Transport、TCP Channel 與傳輸流程
"sdt-transport-optical"| Optical Transport、安全封包與光通訊資料處理
"sdt-transfer"| 共用 Transfer Engine、Channel、Progress、Sender、Receiver
"sdt-transfer-optical"| Optical Transfer Channel 與 Optical Pipeline 整合

4.3 Adapter

Crate| 說明
"sdt-adapter-optical"| 將通用 Hardware I/O 整合至 Optical Transport

4.4 Hardware

Crate| 說明
"sdt-hardware"| 通用 Hardware Core、Device、Provider、Registry、Permission、Session
"sdt-driver-cp2102"| CP2102 USB-to-UART Driver
"sdt-hardware-provider-android"| Android / Termux USB Provider
"sdt-usb-bridge-protocol"| USB Bridge IPC Protocol
"sdt-usb-bridge"| Android USB Bridge 執行程式

4.5 Application

Crate| 說明
"sdt-cli"| 命令列應用程式、檔案瀏覽、TCP 傳輸與平台 Provider 整合

---

## 5. 📦 Core Data Processing

"sdt-core" 是 SDT 的基礎資料處理模組。

它不需要知道資料最後會經過哪一種傳輸媒介。

目前核心包含：
```
sdt-core/
└── src/
    ├── chunk.rs
    ├── hash.rs
    ├── metadata.rs
    ├── reassemble.rs
    ├── receiver.rs
    ├── retry.rs
    ├── sender.rs
    └── lib.rs
```
5.1 Chunk Processing

將原始檔案切分為多個資料區塊。
```
Original File
     │
     ▼
  Chunking
     │
     ├── Chunk 0
     ├── Chunk 1
     ├── Chunk 2
     ├── Chunk 3
     └── ...
```
每個 Chunk 可以獨立進入後續傳輸流程。

5.2 Metadata

管理檔案傳輸所需的相關資訊，例如檔案識別、大小與區塊資訊。

5.3 Hash

使用 Hash 機制協助確認資料完整性。

5.4 Reassembly

接收端將收到的資料區塊重新組合，還原原始檔案。

5.5 Sender / Receiver

分別處理傳送與接收端的資料流程。

5.6 Retry

提供傳輸重試所需的核心邏輯。

以上功能與 TCP、Optical 的實際傳輸實作分離。

---

## 6. 📡 Protocol Architecture

"sdt-protocol" 負責傳輸控制訊息。

控制訊息與原始檔案資料是不同概念。

檔案資料負責承載實際內容；控制訊息負責協調傳輸狀態。

目前傳輸流程涉及：

- Transfer Start
- Transfer Accepted
- ACK
- NACK
- Transfer Abort
- 傳輸完成狀態
- 錯誤與重試相關控制

控制訊息由 Session、Transfer Engine 與對應 Channel 協同處理。

這讓不同 Transport 可以使用各自的資料通道，同時保留一致的傳輸控制模型。

---

## 7. 🔐 Cryptography & Security

SDT 將安全機制獨立於傳輸媒介。

不論資料透過 TCP 或 Optical 傳輸，都不應因為更換媒介而失去既有的安全設計。

7.1 ChaCha20-Poly1305

目前使用：

ChaCha20-Poly1305 AEAD

提供：

- Confidentiality：資料機密性。
- Integrity：資料完整性。
- Authentication：訊息認證。

7.2 Pre-Shared Key

使用 PSK 作為金鑰衍生的基礎。

PSK 為 32-byte 預共享秘密。

傳送端與接收端必須安全取得相同的 PSK。

7.3 HKDF-SHA256

透過 HKDF-SHA256 衍生工作階段與傳輸所需的金鑰。

                  PSK
                   │
                   ▼
              HKDF-SHA256
                   │
          ┌────────┴────────┐
          │                 │
       Session ID       Transfer ID
          │                 │
          └────────┬────────┘
                   │
                   ▼
              Derived Keys
                   │
                   ▼
           ChaCha20-Poly1305

Optical 資料封包另外使用方向區分的金鑰衍生設計，避免不同傳輸方向共用同一組資料金鑰。

7.4 Associated Data

Optical Packet Codec 使用 Associated Data 將封包的識別資訊與加密認證綁定。

目前設計包含：

- Domain Separation。
- Transfer ID。
- Sequence Number。

其目的在於讓封包認證與特定傳輸及封包序號建立關聯。

7.5 Session Security

"sdt-session" 負責：

- Handshake。
- Session 管理。
- Replay Protection。
- 傳輸工作階段識別。

這些功能不屬於單一 Transport 的業務邏輯。

---

## 8. 🤝 Session Management

Session 是一次傳輸活動所需的工作階段管理層。

主要由 "sdt-session" 負責。
```
             Session
                │
       ┌────────┼────────┐
       │        │        │
       ▼        ▼        ▼
   Handshake  Replay   Session
              Protection State
```
Session 與 Transfer 並不是完全相同的概念。

- Session 管理通訊工作階段。
- Transfer 管理具體檔案傳輸。
- Transfer ID 用來識別特定傳輸。
- Session ID 用於工作階段及金鑰衍生關聯。

這種區分能讓同一套傳輸架構保有清楚的狀態管理邊界。

---

## 9. 🔌 Transport Abstraction

"sdt-transport" 提供通用傳輸抽象。

它不應要求上層傳輸核心知道底層使用哪種媒介。

目前主要傳輸方式：

                 Transport
                     │
            ┌────────┴────────┐
            │                 │
            ▼                 ▼
       TCP Transport    Optical Transport
            │                 │
            ▼                 ▼
         Network           Light Signal

TCP

適合一般網路傳輸。

Optical

使用可見光進行資料傳輸。

不同 Transport 可以保有自己的底層協定與 I/O 特性，但上層仍可整合至共用 Transfer Engine。

---

## 10. 🌐 TCP Transport & TCP Adapter

TCP 是目前已實作的主要網路傳輸方式。

相關 Crate：
```
sdt-transport-tcp/
└── src/
    ├── channel.rs
    ├── transfer.rs
    └── lib.rs
```
10.1 TcpTransferChannel

核心介接類型：

"TcpTransferChannel"

它實作共用的 "TransferChannel" 介面。

這是 TCP 與通用 Transfer Engine 之間的橋樑。

               TransferEngine
                      │
                      ▼
              TransferChannel
                      │
                      ▼
              TcpTransferChannel
                      │
                      ▼
                TCP Transport
                      │
                      ▼
                   Network

TCP 不需要自己重新實作整套檔案切塊、接收與重組邏輯。

而是由 "TcpTransferChannel" 將 TCP 通訊能力提供給共用 Transfer Engine。

10.2 TCP Transfer Flow

目前 TCP 傳輸流程包含：

- "send_file_with_timeout"
- "receive_file"
- "send_encrypted"
- "receive_decrypted"
- "send_control"
- "receive_control"

資料與控制訊息分別透過對應的通道處理。
```
Data Flow

Sender
  │
  ▼
TransferEngine
  │
  ▼
TcpTransferChannel
  │
  ▼
Encrypted Data
  │
  ▼
TCP Connection
  │
  ▼
Receiver Channel
  │
  ▼
Decrypted Data
  │
  ▼
TransferEngine
  │
  ▼
Receiver

Control Flow
```
TCP 傳輸也需要控制訊息來協調接收狀態。

包含傳輸接受、ACK、NACK 與相關傳輸控制。

在接收端接受傳輸後，傳送端會進入 ACK 等待與傳輸協調流程，並處理逾時與重試。

10.3 TCP Security

TCP 傳輸保留安全握手與加密通訊流程。

通道包含安全握手、加密資料與控制訊息處理，不是單純使用未加密的 TCP Socket 傳送檔案。

TCP 的安全通道與共用 Transfer Engine 分離。

10.4 TCP Testing

已進行 TCP 傳輸測試，包括：

- Secure Handshake。
- 加密控制訊息。
- 加密資料傳輸。
- 檔案傳輸。
- 空檔案傳輸。
- 重複 ACK 處理。

---

## 11. 💡 Optical Transport & Optical Adapter

光通訊是 SDT 的重要傳輸方向。

與 TCP 不同，Optical 不直接使用一般網路連線傳送檔案資料，而是透過硬體介面將資料轉換為光訊號。

相關 Crate：

sdt-transport-optical/
sdt-transfer-optical/
sdt-adapter-optical/

三者負責不同工作。

11.1 Optical Transport

"sdt-transport-optical" 負責光通訊傳輸層。

目前實作包含：

- Optical Transport。
- Optical Packet Codec。
- 安全封包處理。
- 資料加密與認證。
- Optical 資料傳輸流程。

光通訊使用 Manchester Encoding 作為資料訊號編碼方式。

Optical Transport 不負責整體檔案傳輸的業務協調，而是提供光通訊資料通道。

11.2 Optical Transfer

"sdt-transfer-optical" 負責將 Optical Transport 接入共用 Transfer 架構。

這裡的重點是：

Optical 不需要重新發明一套 Transfer Engine。

它使用共用的傳輸核心與控制模型。

11.3 Optical Adapter

"sdt-adapter-optical" 負責將通用硬體 I/O 與 Optical Transport 連接。

其程式碼包含：
```
sdt-adapter-optical/
└── src/
    ├── adapter.rs
    ├── error.rs
    ├── io.rs
    ├── tests.rs
    └── lib.rs
```
目前主要元件：

- "OpticalAdapter"
- "OpticalIo"
- "CP2102Io"

Adapter 的目的不是讓 Optical Transport 直接依賴 CP2102 Driver。

而是將硬體 I/O 抽象與光通訊傳輸層分開。

目前 "OpticalAdapter::new(handle, UartConfig)" 負責建立介接，並持有 HardwareHandle 與 CP2102Io。

"close()" 則明確關閉 Driver 與 Hardware Session。

這讓硬體資源的生命週期有明確的管理方式。

11.4 Optical Data Channel

Optical 模式採用資料通道與控制通道分離的設計。

                  Sender
                     │
                     ▼
               TransferEngine
                     │
              ┌──────┴──────┐
              │             │
              ▼             ▼
         Optical Data   Secure TCP Control
              │             │
              ▼             ▼
        Optical Adapter  TCP Channel
              │             │
              ▼             ▼
         Laser / Sensor  Control Messages
              │             │
              └──────┬──────┘
                     │
                     ▼
                   Receiver

Optical Data Channel

透過光通訊傳輸實際檔案資料。

Secure TCP Control Channel

透過安全 TCP 通道處理：

- ACK。
- NACK。
- Transfer Start。
- Transfer Abort。
- 重傳與傳輸控制。

這樣的架構讓資料媒介與控制通道分離。

11.5 Optical Packet Security

Optical 資料封包使用 ChaCha20-Poly1305 AEAD。

Packet Codec 的 Associated Data 包含：

- Domain。
- Transfer ID。
- Sequence Number。

金鑰衍生使用 PSK、Session ID、Transfer ID 與傳輸方向資訊。

這使不同方向的資料通道可以使用獨立的衍生金鑰。

11.6 Optical Error Handling

光通訊環境可能遇到資料遺失、封包損壞或接收異常。

因此，Optical Adapter 與 Transfer 協調層需要能夠將可恢復的錯誤反映至上層控制流程。

再透過 Secure TCP 控制通道進行 NACK 或重傳協調。

目前已實作 Optical Transfer Pipeline 與相關軟體測試。

注意： CRC32 不應描述為現行 Optical Packet Codec 的必要封包格式；現行安全封包設計以 AEAD 認證為主。

---

## 12. 🔄 Transfer Engine

"sdt-transfer" 是 SDT 最重要的共用傳輸模組之一。

它負責讓不同 Transport 使用一致的檔案傳輸流程。

主要元件：
```
sdt-transfer/
└── src/
    ├── channel.rs
    ├── engine.rs
    ├── progress.rs
    ├── receiver.rs
    └── lib.rs
```
12.1 TransferEngine

"TransferEngine" 負責協調傳輸流程。

它不需要直接操作 TCP Socket 或 USB Device。

它依賴抽象的 Transfer Channel。

                 TransferEngine
                        │
                        ▼
                  TransferChannel
                        │
              ┌─────────┴─────────┐
              │                   │
              ▼                   ▼
       TCP Channel         Optical Channel
              │                   │
              ▼                   ▼
        TCP Transport      Optical Transport

12.2 TransferChannel

Transfer Channel 是 Transfer Engine 與不同傳輸實作之間的介面。

TCP 與 Optical 可以提供不同的 Channel 實作。

上層傳輸流程不需要因此複製一份。

12.3 ACK / NACK

傳輸協調流程會處理：

- ACK：確認資料接收。
- NACK：通知需要重新處理的資料。
- Timeout：等待確認逾時。
- Retry Limit：限制重試次數。

12.4 Duplicate Packet Handling

傳輸過程中可能收到重複資料或重複控制訊息。

Transfer Engine 需要處理這些情況，避免重複資料破壞接收流程。

12.5 Hash Verification

傳輸完成後，使用 SHA-256 等完整性驗證流程確認資料。

若發生 HashMismatch，則不能將資料視為成功完成的傳輸。

12.6 Abort

傳輸過程中若發生不可恢復錯誤，可以透過 Abort 流程終止傳輸。

12.7 Progress

提供傳輸進度相關資訊，讓 CLI 或其他上層應用程式能呈現目前狀態。

---

## 13. 🧰 Hardware Abstraction

"sdt-hardware" 是平台無關的硬體抽象層。

這個 Crate 不應直接依賴 Android、Linux、macOS 或 Windows 的特定 API。

目前包含：
```
sdt-hardware/
└── src/
    ├── capability.rs
    ├── device.rs
    ├── error.rs
    ├── events.rs
    ├── handle.rs
    ├── manager.rs
    ├── permission.rs
    ├── provider.rs
    ├── registry.rs
    ├── session.rs
    ├── usb.rs
    └── lib.rs
```
13.1 Hardware Provider

Provider 負責將特定平台的硬體存取能力提供給 Hardware Core。

Hardware Core 不需要知道 Provider 的內部實作方式。

13.2 Device Registry

管理已註冊的硬體 Provider 與裝置資訊。

13.3 Capability

描述硬體裝置能提供的能力。

讓上層可以依照能力判斷裝置是否適用。

13.4 Permission

將硬體權限管理納入抽象架構。

不同作業系統的權限機制可以由對應 Provider 處理。

13.5 Hardware Session

管理硬體裝置的使用工作階段與資源生命週期。

13.6 HardwareHandle

透過 Hardware Handle 讓上層使用硬體抽象，而不是直接操作平台專屬資源。

這也是 Optical Adapter 能夠與 CP2102 Driver 解耦的重要基礎。

---

## 14. 🖥️ Cross-platform USB Provider Architecture

SDT 的硬體架構並不以 Android 為終點。

目前 Android Provider 已經實作，但未來可以加入其他作業系統的通用 USB Provider。

預定架構：
```
                 sdt-hardware
                       │
                       ▼
                Hardware Manager
                       │
                       ▼
                Hardware Provider
                       │
        ┌──────────────┼──────────────┐
        │              │              │              │
        ▼              ▼              ▼              ▼
 Android Provider  Linux Provider  macOS Provider  Windows Provider 
        │              │              │              │
        ▼              ▼              ▼              ▼
 Termux USB API    Linux USB API   macOS USB API   Windows USB API 
        │              │              │
        └──────────────┼──────────────┘
                       │
                       ▼
                 USB Device
```
Windows 未來也會加入：

                 sdt-hardware
                       │
          ┌────────────┼────────────┐
          │            │            │
          ▼            ▼            ▼
       Android       Linux        macOS
          │            │            │
          └────────────┼────────────┘
                       │
                       ▼
                    Windows
                       │
                       ▼
                   USB Device

更完整的目標架構：

                    Hardware Core
                          │
                   Hardware Manager
                          │
              ┌───────────┼───────────┐
              │           │           │             │
              ▼           ▼           ▼             ▼
          Android      Desktop      Desktop        Windows 
          Provider     Provider     Provider.         │
              │           │           │             ▼
              ▼           ▼           ▼         USB Provider 
           Termux        Linux        macOS.       
          USB Layer    USB Layer     USB Layer

Planned Providers

Provider| 平台| 狀態
Android Provider| Android / Termux| ✅ 已實作
Linux USB Provider| Linux| 📋 規劃中
macOS USB Provider| macOS| 📋 規劃中
Windows USB Provider| Windows| 📋 規劃中

未來 Desktop Provider 可以使用符合各平台特性的 USB 存取介面。

可能涉及：

- Linux USB 存取介面。
- macOS IOKit / USB 存取介面。
- Windows USB API。

實際採用的底層實作仍待設計與驗證。

Important Design Rule

不要把 USB 平台相容性寫進 CP2102 Driver。

CP2102 Driver 應只負責 CP2102 裝置協定與操作。

平台差異應該留在 Provider 層。

這樣未來新增 Linux、macOS、Windows Provider 時，不需要為每個平台重新實作一套 CP2102 Driver。

---

## 15. 🔧 CP2102 USB-to-UART Driver

"sdt-driver-cp2102" 是獨立硬體 Driver。

目前識別資訊：

Vendor ID:  0x10C4
Product ID: 0xEA60

主要模組：
```
sdt-driver-cp2102/
└── src/
    ├── config.rs
    ├── device.rs
    ├── driver.rs
    ├── error.rs
    └── lib.rs
```
Responsibilities

- CP2102 裝置識別。
- USB Interface 管理。
- Endpoint 處理。
- USB Interface Claim / Release。
- UART Configuration。
- Bulk I/O。
- Driver Error Handling。

Default UART Configuration
```
Baud Rate : 9600
Data Bits : 8
Parity    : None
Stop Bits : 1
```
Driver 不負責：

- 檔案切塊。
- 傳輸重試。
- Optical Transfer 協調。
- Android USB 權限。
- Termux USB Bridge IPC。

這些責任由其他層級處理。

---

## 16. 📱 Android USB Provider & USB Bridge

Android 平台有自己的 USB 權限與裝置存取流程。

因此 SDT 不直接將 Android USB 操作寫入通用 Hardware Core。

目前透過：

- "sdt-hardware-provider-android"
- "sdt-usb-bridge-protocol"
- "sdt-usb-bridge"

完成整合。

16.1 Android Provider

負責：

- Termux USB 裝置探索（需對應版本的Termux:API)。
- USB 權限與裝置存取整合。
- Hardware Provider 註冊。
- Device Discovery。
- USB Session 管理。
- Bridge IPC 整合。

16.2 USB Bridge

USB Bridge 將 Termux 的 USB 裝置存取能力提供給 SDT 主程式。

              SDT Application
                     │
                     ▼
          Android Hardware Provider
                     │
                     ▼
               USB Bridge Client
                     │
                     ▼
               IPC Protocol
                     │
                     ▼
              sdt-usb-bridge
                     │
                     ▼
               termux-usb
                     │
                     ▼
                 USB Device

16.3 IPC Protocol

"sdt-usb-bridge-protocol" 負責 Bridge 與 Client 之間的通訊格式。

目前採用：

- JSON 訊息。
- Length-prefixed framing。
- 1 MiB 訊息大小限制。

這讓 Bridge 與主程式之間具有明確的訊息邊界。

16.4 Device Discovery

Android / Termux 的 USB 裝置探索與一般 Desktop USB Provider 不同。

目前裝置探索流程會先取得裝置資訊，並在開啟裝置描述資訊後處理完整的 VID / PID 等資料。

這些平台差異被保留在 Android Provider，而不是洩漏到通用 Hardware Core。

---

## 17. 🖥️ CLI Application

"sdt-cli" 是 SDT 的命令列應用程式。

目前已整合：

- 互動式檔案瀏覽。
- TCP Send。
- TCP Receive。
- Transfer Engine。
- Android Hardware Provider Feature。
- Termux USB Bridge 啟動整合。

Cargo Feature

Android Provider 採用 Optional Dependency 與 Feature 管理。
```
termux-provider = ["dep:sdt-hardware-provider-android"]
```
這樣一般 CLI 不需要強制依賴 Android 專屬 Provider。

Runtime Selection

在啟用 "termux-provider" 時，CLI 會使用 "run_termux()"：

1. 建立 Termux USB Backend。
2. 註冊 Android Hardware Provider。
3. 啟動對應的硬體管理流程。

未啟用 Feature 時則使用一般 "run()"。

這讓平台專屬執行環境與一般 CLI 執行路徑分開。

Current Optical CLI Status

Optical CLI 目前仍有 Simulation 流程。

實體 Optical Provider 的完整執行入口與端到端硬體整合尚未完成。

---

## 18. ⚙️ Scripts & Configuration

目前提供兩個主要 Shell Scripts。

18.1 sdt-psk.sh

用途：產生及管理本機 PSK 檔案。

主要特性：

- 使用 "/dev/urandom" 產生隨機資料。
- 產生 32-byte PSK。
- 建立 SDT 設定目錄。
- 不覆寫既有 PSK。
- 設定金鑰檔案權限為 600。

預設檔案：
```
~/.config/sdt/sdt.psk
```
傳送端與接收端必須安全地共享相同的 PSK。

18.2 sdt-android.sh

用途：Android / Termux 專屬啟動腳本。

主要工作：

- 建置 USB Bridge。
- 使用 "termux-provider" Feature 建置 CLI。
- 設定 "SDT_USB_BRIDGE_PATH"。
- 啟動 SDT CLI。

這個 Script 是 Android / Termux 啟動入口，不是通用跨平台啟動程式。

---

## 19. 🧪 Testing

SDT 使用各 Crate 獨立測試與 Workspace 整合測試。

目前測試涵蓋：

Core

- Chunk。
- Hash。
- Metadata。
- Reassembly。
- Sender / Receiver。
- Retry。

Transport

- TCP Transport。
- Optical Transport。
- Channel 整合。
- 傳輸流程。

Security

- ChaCha20-Poly1305。
- Key Derivation。
- Session。
- Handshake。
- Replay Protection。

Transfer

- Transfer Engine。
- ACK / NACK。
- Timeout。
- Retry。
- Duplicate Packet。
- HashMismatch。
- Abort。
- Optical Pipeline。

Hardware

- Hardware Manager。
- Provider Registry。
- Device。
- Permission。
- Session。
- USB Bridge。
- CP2102 Driver。
- Optical Adapter。

Test Results

目前已完多次 Workspace 測試：

349 tests passed

另外，CP2102 Driver 與 Optical Adapter 也完成獨立測試。

這些結果代表軟體模組及其 Mock / 測試環境通過，不代表實體硬體端到端測試已經完成。

---

## 20. 📊 Development Status

Component| Status
Rust Workspace| ✅ Implemented
Core Data Processing| ✅ Implemented
Protocol| ✅ Implemented
Cryptography| ✅ Implemented
Encoding| ✅ Implemented
Session Management| ✅ Implemented
TCP Transport| ✅ Implemented
TCP Transfer Channel| ✅ Implemented
Secure TCP Communication| ✅ Implemented
Optical Transport| ✅ Implemented
Optical Packet Codec| ✅ Implemented
Optical Transfer Pipeline| ✅ Implemented
Secure TCP Control Channel| ✅ Implemented
Transfer Engine| ✅ Implemented
Hardware Core| ✅ Implemented
Android USB Provider| ✅ Implemented
USB Bridge| ✅ Implemented
CP2102 Driver| ✅ Implemented
Optical Adapter| ✅ Implemented
CLI TCP Workflow| ✅ Implemented
CLI Android Feature| ✅ Integrated
Optical CLI Simulation| ✅ Available
Linux USB Provider| 📋 Planned
macOS USB Provider| 📋 Planned
Windows USB Provider| 📋 Planned
Physical CP2102 Validation| ⏳ Pending
Physical Optical Validation| ⏳ Pending
Full Optical Hardware E2E| ⏳ Pending

---

## 21. 🚀 Future Expansion

SDT 的架構預留了多種擴充方向。

21.1 Cross-platform USB

未來加入：

- Linux USB Provider。
- macOS USB Provider。
- Windows USB Provider。

讓同一套 Hardware Core 能夠在不同作業系統下使用。

21.2 Additional Drivers

目前 Driver 以 CP2102 為主。

未來可在不修改 Hardware Core 的前提下，加入其他 USB-to-UART 裝置 Driver。

21.3 Additional Transports

Transport 抽象不應只限於 TCP 與 Optical。

未來可依照架構需求加入其他傳輸媒介，而不必重新設計整個檔案傳輸核心。

21.4 Desktop Integration

在通用 USB Provider 完成後，可讓 SDT CLI 或其他應用程式在 Linux、macOS、Windows 上使用相同的硬體管理架構。

21.5 Physical Optical Validation

後續需要使用實際硬體驗證：

- CP2102 USB-to-UART。
- KY-008 Laser。
- Photodiode Sensor。
- UART 訊號傳輸。
- Optical Data Channel。
- Secure TCP Control Channel。
- 完整檔案傳輸與重組。

---

## 22. 📌 Project Scope

目前 SDT 的傳輸範圍以單一檔案為主。

Supported File Types

SDT 不需要理解檔案內部格式。

只要能以原始 Bytes 讀取，就能交給傳輸核心處理。

例如：

- TXT
- PDF
- PNG
- JPG
- ZIP
- TAR
- GZ
- MP3
- MP4
- html
- 等等其他一般檔案

ZIP、TAR、GZ 都會作為一般單一檔案傳輸，不會自動解壓縮、解析或遞迴處理資料夾。

Current Exclusions

目前不包含：

- 資料夾遞迴傳輸。
- 自動壓縮與解壓縮。
- 通用 Desktop USB Provider 的已完成實作。
- 已驗證的實體 Optical 端到端傳輸。

---

## 23. 🛠️ Build & Development

SDT 使用 Cargo Workspace。

Run Workspace Tests
```
cargo test --workspace
```
Format Check
```
cargo fmt --all -- --check
```
Clippy
```
cargo clippy --workspace --all-targets -- -D warnings
```
Check CLI
```
cargo check -p sdt-cli
```
Check CLI with Android Provider
```
cargo check -p sdt-cli --features termux-provider
```
Build Android / Termux Components
```
cargo build \
  -p sdt-usb-bridge \
  -p sdt-cli \
  --features sdt-cli/termux-provider
```
Environmental settings / operation 
```
export SDT_USB_BRIDGE_PATH="$PWD/target/debug/sdt-usb-bridge”

cargo run -p sdt-cli --features termux-provider
```
目前已有整合腳本可用

---

## 📜 License

- Apache2.0

---

## 🦀 Project Philosophy

SDT 的重點不是讓某一種傳輸方式變得複雜。

而是將複雜度拆分，讓每個模組只需要處理自己負責的事情。

TCP 可以是一種 Transport。

Optical 可以是另一種 Transport。

Android、Linux、macOS、Windows 可以提供不同的 Hardware Provider。

CP2102 可以是其中一種 Driver。

但它們不應該決定整個系統的架構。

             One Transfer Core
                     │
          ┌──────────┴──────────┐
          │                     │
          ▼                     ▼
      TCP Transport       Optical Transport
          │                     │
          ▼                     ▼
       Network              Hardware
                                │
                      ┌─────────┴─────────┐
                      │         │         │
                      ▼         ▼         ▼
                   Android   Linux     Desktop
                   Provider  Provider  Providers
---

## 🔥 In shor 

- One Core. Multiple Transports. Independent Hardware.

---

## 📬 聯繫創作者

- Gmail: b0953166696@gmail.com
- 本人17歲 🤔 做的不好請見諒
- 獨立開發 ＆ AI 協作
- 緩慢更新 ＆ 除錯
- 純手機 Termux 開發 👀
- 持續開發中…

---

## 👀 作品 & 產品集

- [SDT-Secure-Data-Transmission](https://github.com/a370373/SDT-Secure-Data-Transmission)
- [Social-Chat-AI-Agent-System](https://github.com/a370373/SCAS-Social-Chat-AI-Agent-System)
- [MySSH](https://github.com/a370373/MySSS-Server/tree/main)
- [UTE-Universal Training Engine](https://github.com/a370373/UTE-Universal-Training-Engine)
- [0-or-1](https://github.com/a370373/0-or-1)
- [MyDNS](https://github.com/a370373/MyDNS/tree/main)
- [Cyber-Fly-Android-Bridge](https://github.com/a370373/Cyber-Fly-Android-Bridge)
- [My-ADB-Shell](https://github.com/a370373/My-ADB-Shell/tree/main)
- [Cyber-Fly](https://github.com/a370373/Cyber-Fly)
- [MyOS](https://github.com/a370373/MyOS)
- [RWM-1:1 Real World Minecraft](https://github.com/a370373/RWM-Real-World-Minecraft)
- [MyAI - Offline Personal AI Agent System](https://github.com/a370373/MyAI-Offline-Personal-AI-Agent-System-/tree/main)
- [WCL - Web Clone Lab](https://github.com/a370373/web-clone-lab/)
- 持續增加中… 👀

---

## 🤖 AI 協作

SDT 由 a370373/XRH 發起、設計與開發。

開發過程中使用 OpenAI ChatGPT 作為 AI 協作夥伴，協助進行技術分析、程式碼檢查、除錯與文件整理。

Human-directed Development · AI-assisted Engineering
