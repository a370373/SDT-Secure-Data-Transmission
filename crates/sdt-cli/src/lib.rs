use sdt_adapter_optical::OpticalAdapter;
use sdt_core::{RetryConfig, Sender};
use sdt_driver_cp2102::{CP2102_PRODUCT_ID, CP2102_VENDOR_ID, UartConfig};
use sdt_hardware::HardwareManager;
use sdt_transfer::{TransferProgress, TransferProgressEvent};
use sdt_transfer_optical::{receive_file_optical_with_progress, send_file_optical_with_progress};
use sdt_transport::Transport;
use sdt_transport_optical::{OpticalTransport, SimulatedOpticalIo};
use sdt_transport_tcp::{
    SecureTcpTransport, TcpListener, receive_file_with_progress, send_file_with_progress,
};
use std::thread;
use std::time::Duration;

use std::env;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn clear_screen() {
    print!("\x1B[2J\x1B[H");
    let _ = io::stdout().flush();
}

fn load_psk(path: &Path) -> Result<[u8; 32]> {
    let bytes = fs::read(path)?;

    if bytes.len() != 32 {
        return Err("PSK 檔案必須剛好包含 32 bytes".into());
    }

    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn random_transfer_id() -> Result<[u8; 16]> {
    let mut id = [0u8; 16];
    getrandom::fill(&mut id)?;
    Ok(id)
}

fn render_progress_line(label: &str, progress: &TransferProgress, completed: bool) {
    let percentage = if completed {
        100
    } else if progress.total_bytes == 0 {
        0
    } else {
        ((progress.transferred_bytes as u128 * 100) / progress.total_bytes as u128) as u64
    };

    let bar_width = 24usize;
    let filled = (percentage as usize * bar_width / 100).min(bar_width);
    let bar = format!("{}{}", "=".repeat(filled), " ".repeat(bar_width - filled));

    print!(
        "\r{label:8} [{bar}] {percentage:3}%  {}/{} bytes  chunks {}/{}",
        progress.transferred_bytes,
        progress.total_bytes,
        progress.completed_chunks,
        progress.total_chunks,
    );

    if completed {
        println!();
    }

    let _ = io::stdout().flush();
}

fn render_progress_event(event: TransferProgressEvent) {
    match event {
        TransferProgressEvent::Started(progress) => {
            println!(
                "\n傳輸開始：{} bytes，{} chunks",
                progress.total_bytes, progress.total_chunks
            );
            render_progress_line("準備中", &progress, false);
        }

        TransferProgressEvent::Updated(progress) => {
            render_progress_line("傳輸中", &progress, false);
        }

        TransferProgressEvent::Retransmitting {
            progress,
            sequence,
            attempts,
            reason,
        } => {
            println!("\n正在重傳 Chunk #{sequence}，第 {attempts} 次嘗試，原因：{reason}");
            render_progress_line("傳輸中", &progress, false);
        }

        TransferProgressEvent::Verifying(progress) => {
            println!();
            println!(
                "傳輸資料已接收，正在驗證完整性... ({}/{} bytes)",
                progress.transferred_bytes, progress.total_bytes
            );
        }

        TransferProgressEvent::Completed(progress) => {
            render_progress_line("已完成", &progress, true);
            println!("傳輸完整性驗證成功。");
        }
    }
}

fn send(address: &str, source: &Path, key_path: &Path) -> Result<()> {
    let key = load_psk(key_path)?;

    if !source.is_file() {
        return Err("來源路徑不是一般檔案".into());
    }

    let mut sender =
        Sender::<File>::from_path_with_policy(source, sdt_transport_tcp::TCP_CHUNK_POLICY)?;
    let metadata = sender.metadata().clone();

    println!("正在連線至 {address} ...");

    let mut connection = SecureTcpTransport::connect(address, &key)?;

    println!("安全 Session 已建立");
    println!("檔案大小：{} bytes", metadata.file_size);
    println!("開始傳送...");

    let transfer_id = random_transfer_id()?;

    send_file_with_progress(
        &mut connection,
        &mut sender,
        transfer_id,
        RetryConfig::default(),
        render_progress_event,
    )?;

    println!("傳輸完成，來源檔案已驗證。");
    Ok(())
}

fn safe_filename(name: &str) -> Result<&str> {
    let path = Path::new(name);
    let mut components = path.components();

    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(name),
        _ => Err("檔名只能是單一檔案名稱，不可包含路徑".into()),
    }
}

fn receive(address: &str, output_dir: &Path, key_path: &Path, filename: &str) -> Result<()> {
    let key = load_psk(key_path)?;

    if !output_dir.is_dir() {
        return Err("接收目錄不存在或不是目錄".into());
    }

    let filename = safe_filename(filename)?;
    let destination = output_dir.join(filename);

    if destination.exists() {
        return Err("目的檔案已存在，拒絕覆蓋".into());
    }

    let listener = TcpListener::bind(address)?;
    println!("正在監聽 {address} ...");

    let (tcp, peer) = listener.accept()?;
    println!("收到連線：{peer}");

    let mut connection = SecureTcpTransport::responder(tcp, &key)?;
    println!("安全 Session 已建立，準備接收。");

    let transfer_id = random_transfer_id()?;
    let transfer_id_hex: String = transfer_id
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    let temp_path = output_dir.join(format!(".sdt-{transfer_id_hex}.part"));

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&temp_path)?;

    let result = receive_file_with_progress(&mut connection, file, render_progress_event);

    let received_file = match result {
        Ok(file) => file,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
    };

    received_file.sync_all()?;
    drop(received_file);

    let mut destination_file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)
    {
        Ok(file) => file,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
    };

    let copy_result = (|| -> io::Result<()> {
        let mut source_file = File::open(&temp_path)?;
        io::copy(&mut source_file, &mut destination_file)?;
        destination_file.sync_all()?;
        Ok(())
    })();

    drop(destination_file);

    if let Err(error) = copy_result {
        let _ = fs::remove_file(&destination);
        let _ = fs::remove_file(&temp_path);
        return Err(error.into());
    }

    fs::remove_file(&temp_path)?;

    println!("接收完成：{}", destination.display());
    println!("檔案已通過傳輸完整性驗證。");

    Ok(())
}

// ------------------------------------------------------------
// Optical Backend API
// ------------------------------------------------------------

/// Send a file through any OpticalIo backend.
///
/// The backend is injected by the caller. This function does not
/// depend on a particular USB device, operating system or provider.
fn send_optical_with_backend<T: Transport>(
    address: &str,
    source: &Path,
    key_path: &Path,
    optical: &mut T,
) -> Result<()> {
    let key = load_psk(key_path)?;

    if !source.is_file() {
        return Err("來源路徑不是一般檔案".into());
    }

    let mut sender =
        Sender::<File>::from_path_with_policy(source, sdt_transfer_optical::OPTICAL_CHUNK_POLICY)?;
    let metadata = sender.metadata().clone();

    println!("正在建立 Secure TCP 控制連線至 {address} ...");
    let mut connection = SecureTcpTransport::connect(address, &key)?;

    println!("安全 Session 已建立");
    println!("資料通道：Optical");
    println!("控制通道：Secure TCP");
    println!("檔案大小：{} bytes", metadata.file_size);
    println!("開始傳送...");

    send_file_optical_with_progress(
        &mut sender,
        optical,
        &mut connection,
        &key,
        Duration::from_secs(5),
        render_progress_event,
    )?;

    println!("Optical 傳輸完成，來源檔案未被刪除。");
    Ok(())
}

/// Receive a file through an injected OpticalIo backend.
///
/// The TCP listener is supplied by the caller so that the same
/// function can be used by both real providers and simulation.
fn receive_optical_with_backend<T: Transport>(
    listener: TcpListener,
    output_dir: &Path,
    key_path: &Path,
    filename: &str,
    optical: &mut T,
) -> Result<()> {
    let key = load_psk(key_path)?;

    if !output_dir.is_dir() {
        return Err("接收目錄不存在或不是目錄".into());
    }

    let filename = safe_filename(filename)?;
    let destination = output_dir.join(filename);

    if destination.exists() {
        return Err("目的檔案已存在，拒絕覆蓋".into());
    }

    let address = listener.local_addr()?;
    println!("正在監聽 Secure TCP 控制通道：{address}");

    let (tcp, peer) = listener.accept()?;
    println!("收到控制連線：{peer}");

    let mut connection = SecureTcpTransport::responder(tcp, &key)?;

    println!("安全 Session 已建立");
    println!("資料通道：Optical");
    println!("控制通道：Secure TCP");
    println!("準備接收...");

    let transfer_id = random_transfer_id()?;
    let transfer_id_hex: String = transfer_id
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    let temp_path = output_dir.join(format!(".sdt-optical-{transfer_id_hex}.part"));

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&temp_path)?;

    let received_file = match receive_file_optical_with_progress(
        file,
        optical,
        &mut connection,
        &key,
        Duration::from_secs(30),
        render_progress_event,
    ) {
        Ok(file) => file,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
    };

    received_file.sync_all()?;
    drop(received_file);

    let mut destination_file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)
    {
        Ok(file) => file,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
    };

    let copy_result = (|| -> io::Result<()> {
        let mut source_file = File::open(&temp_path)?;
        io::copy(&mut source_file, &mut destination_file)?;
        destination_file.sync_all()?;
        Ok(())
    })();

    drop(destination_file);

    if let Err(error) = copy_result {
        let _ = fs::remove_file(&destination);
        let _ = fs::remove_file(&temp_path);
        return Err(error.into());
    }

    fs::remove_file(&temp_path)?;

    println!("Optical 接收完成：{}", destination.display());
    println!("檔案已通過傳輸完整性驗證。");

    Ok(())
}

/// End-to-end Optical simulation using two in-memory endpoints
/// and a localhost Secure TCP control channel.
fn optical_simulation_test(
    source: &Path,
    output_dir: &Path,
    key_path: &Path,
    filename: &str,
) -> Result<()> {
    if !source.is_file() {
        return Err("來源路徑不是一般檔案".into());
    }

    if !output_dir.is_dir() {
        return Err("接收目錄不存在或不是目錄".into());
    }

    safe_filename(filename)?;

    let destination = output_dir.join(filename);
    if destination.exists() {
        return Err("目的檔案已存在，拒絕覆蓋".into());
    }

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;

    // Limit reads to exercise partial-read handling.
    let (sender_io, receiver_io) = SimulatedOpticalIo::pair_with_max_read_size(7);

    println!("\n========== Optical Simulation ==========");
    println!("資料通道：Simulated Optical");
    println!("控制通道：localhost Secure TCP");
    println!("控制地址：{address}");
    println!("讀取限制：每次最多 7 bytes");
    println!("注意：這是同一程序內的軟體模擬，不代表實體光學硬體已連接。");

    let receiver_output_dir = output_dir.to_path_buf();
    let receiver_key_path = key_path.to_path_buf();
    let receiver_filename = filename.to_string();

    let receiver_thread = thread::spawn(move || {
        let mut optical = OpticalTransport::new(receiver_io);
        receive_optical_with_backend(
            listener,
            &receiver_output_dir,
            &receiver_key_path,
            &receiver_filename,
            &mut optical,
        )
        .map_err(|error| error.to_string())
    });

    let mut sender_optical = OpticalTransport::new(sender_io);
    let send_result =
        send_optical_with_backend(&address.to_string(), source, key_path, &mut sender_optical);

    // The sender backend and TCP connection are dropped when the
    // function returns, allowing the receiver to observe disconnects.
    let receive_result = receiver_thread
        .join()
        .map_err(|_| "Optical Receiver 執行緒異常結束".to_string())?;

    if let Err(error) = send_result {
        return Err(format!("Optical Sender 失敗：{error}").into());
    }

    if let Err(error) = receive_result {
        return Err(format!("Optical Receiver 失敗：{error}").into());
    }

    println!("\nSimulation Test 完成。");
    println!("接收檔案：{}", destination.display());

    Ok(())
}

// ------------------------------------------------------------
// Interactive CLI
// ------------------------------------------------------------

fn read_input(prompt: &str) -> Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;

    Ok(input.trim().to_string())
}

fn ask_required(prompt: &str) -> Result<String> {
    loop {
        let value = read_input(prompt)?;

        if !value.is_empty() {
            return Ok(value);
        }

        println!("輸入不可為空。");
    }
}

fn home_directory() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(home) = env::var_os("USERPROFILE") {
            return Some(PathBuf::from(home));
        }

        if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
            let mut combined = drive;
            combined.push(path);
            return Some(PathBuf::from(combined));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = env::var_os("HOME") {
            return Some(PathBuf::from(home));
        }
    }

    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn expand_tilde(input: &str) -> PathBuf {
    let Some(rest) = input.strip_prefix('~') else {
        return PathBuf::from(input);
    };

    if !rest.is_empty() && !rest.starts_with('/') && !rest.starts_with('\\') {
        return PathBuf::from(input);
    }

    let Some(home) = home_directory() else {
        return PathBuf::from(input);
    };

    let rest = rest.trim_start_matches(['/', '\\']);

    if rest.is_empty() {
        home
    } else {
        home.join(rest)
    }
}

fn format_file_size(size: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

    let mut value = size as f64;
    let mut unit = 0;

    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        format!("{} {}", size, UNITS[unit])
    } else {
        format!("{:.2} {}", value, UNITS[unit])
    }
}

fn browse_path(select_directory: bool) -> Result<PathBuf> {
    const PAGE_SIZE: usize = 20;

    let current_dir = env::current_dir()?;
    let mut current = home_directory()
        .filter(|path| path.is_dir())
        .unwrap_or(current_dir);

    let mut show_hidden = false;
    let mut page = 0usize;

    loop {
        clear_screen();
        println!("目前目錄：{}", current.display());
        println!("----------------------------------------");

        let read_result = fs::read_dir(&current);

        let read_dir = match read_result {
            Ok(entries) => entries,
            Err(error) => {
                if error.kind() == io::ErrorKind::PermissionDenied {
                    println!("無權限讀取此目錄。");
                } else {
                    println!("無法讀取目錄：{error}");
                }

                println!("  .. 返回上一層");
                println!("  r 重新嘗試");
                println!("  q 取消");

                match read_input("選擇：")?.as_str() {
                    ".." => {
                        if let Some(parent) = current.parent() {
                            current = parent.to_path_buf();
                        }
                        page = 0;
                    }
                    "r" | "R" => {}
                    "q" | "Q" => return Err("已取消選擇".into()),
                    _ => println!("無效的選擇。"),
                }

                continue;
            }
        };

        let mut directories = Vec::new();
        let mut files = Vec::new();

        for entry in read_dir {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    println!("略過無法讀取的項目：{error}");
                    continue;
                }
            };

            let name = entry.file_name();
            let hidden = name.to_string_lossy().starts_with('.');

            if hidden && !show_hidden {
                continue;
            }

            let path = entry.path();
            let is_dir = path.is_dir();

            let size = if is_dir {
                None
            } else {
                match fs::metadata(&path) {
                    Ok(metadata) => Some(metadata.len()),
                    Err(_) => None,
                }
            };

            let item = (name, path, size);

            if is_dir {
                directories.push(item);
            } else {
                files.push(item);
            }
        }

        directories.sort_by(|a, b| a.0.cmp(&b.0));
        files.sort_by(|a, b| a.0.cmp(&b.0));

        let mut entries = directories;
        entries.extend(files);

        let total = entries.len();
        let page_count = total.div_ceil(PAGE_SIZE);
        let max_page = page_count.saturating_sub(1);

        page = page.min(max_page);

        let start_index = page * PAGE_SIZE;
        let end_index = (start_index + PAGE_SIZE).min(total);

        println!(
            "項目：{} | 隱藏檔案：{} | 第 {}/{} 頁",
            total,
            if show_hidden { "顯示" } else { "隱藏" },
            if page_count == 0 { 0 } else { page + 1 },
            page_count
        );

        println!("----------------------------------------");

        let page_entries = &entries[start_index..end_index];

        let directory_count = page_entries
            .iter()
            .take_while(|(_, path, _)| path.is_dir())
            .count();

        let has_files = directory_count < page_entries.len();

        if directory_count > 0 {
            println!("[目錄]");
        }

        if has_files && directory_count == 0 {
            println!("[檔案]");
        }

        for (index, (name, path, size)) in page_entries.iter().enumerate() {
            if index == directory_count && directory_count > 0 {
                println!();
                println!("[檔案]");
            }

            let label = name.to_string_lossy();

            if path.is_dir() {
                println!("  {}. [目錄] {}/", index + 1, label);
            } else {
                let size = match size {
                    Some(size) => format_file_size(*size),
                    None => "大小未知".to_string(),
                };

                println!("  {}. [檔案] {} ({})", index + 1, label, size);
            }
        }

        if total == 0 {
            println!("  （沒有可顯示的項目）");
        }

        println!("----------------------------------------");
        println!("  n   下一頁");
        println!("  p   上一頁");
        println!("  h   切換隱藏檔案");
        println!("  ..  返回上一層");
        println!(
            "  .   {}",
            if select_directory {
                "選擇目前目錄"
            } else {
                "目前目錄不可作為檔案"
            }
        );
        println!("  q   取消");

        let choice = read_input("選擇項目：")?;

        match choice.as_str() {
            "q" | "Q" => return Err("已取消選擇".into()),

            "h" | "H" => {
                show_hidden = !show_hidden;
                page = 0;
            }

            "n" | "N" => {
                if page < max_page {
                    page += 1;
                } else {
                    println!("已經是最後一頁。");
                }
            }

            "p" | "P" => {
                if page > 0 {
                    page -= 1;
                } else {
                    println!("已經是第一頁。");
                }
            }

            ".." => {
                if let Some(parent) = current.parent() {
                    current = parent.to_path_buf();
                    page = 0;
                }
            }

            "." if select_directory => {
                return Ok(current);
            }

            "." => {
                println!("請選擇一個檔案。");
            }

            _ => {
                let index = match choice.parse::<usize>() {
                    Ok(number) if number > 0 && number <= end_index - start_index => {
                        start_index + number - 1
                    }
                    _ => {
                        println!("無效的選擇。");
                        continue;
                    }
                };

                let (_, path, _) = &entries[index];

                if path.is_dir() {
                    if select_directory {
                        let confirm = read_input("選擇這個目錄？(y/N)：")?;

                        if confirm.eq_ignore_ascii_case("y") {
                            return Ok(path.clone());
                        }
                    }

                    current = path.clone();
                    page = 0;
                } else if !select_directory {
                    return Ok(path.clone());
                } else {
                    println!("這不是目錄，請重新選擇。");
                }
            }
        }
    }
}

fn choose_path(select_directory: bool) -> Result<PathBuf> {
    loop {
        println!();
        println!("1. 瀏覽{}", if select_directory { "目錄" } else { "檔案" });
        println!("2. 手動輸入路徑");
        println!("0. 返回");

        match read_input("選擇：")?.as_str() {
            "1" => return browse_path(select_directory),

            "2" => {
                let input = ask_required("輸入路徑：")?;
                let path = expand_tilde(&input);

                if select_directory && path.is_dir() {
                    return Ok(path);
                }

                if !select_directory && path.is_file() {
                    return Ok(path);
                }

                println!("路徑不存在，或類型不符合要求。");
            }

            "0" => return Err("已取消選擇".into()),

            _ => println!("無效的選擇。"),
        }
    }
}

fn interactive_send() -> Result<()> {
    println!();
    println!("========== TCP Sender ==========");

    let address = ask_required("Receiver IP:PORT：")?;
    let source = choose_path(false)?;
    let key_path = expand_tilde(&ask_required("PSK 檔案路徑：")?);

    println!();
    println!("來源檔案：{}", source.display());
    println!("PSK 檔案：{}", key_path.display());

    let confirm = read_input("開始傳送？(Y/n)：")?;

    if confirm.eq_ignore_ascii_case("n") {
        println!("已取消傳送。");
        return Ok(());
    }

    send(&address, &source, &key_path)
}

fn interactive_receive() -> Result<()> {
    println!();
    println!("========== TCP Receiver ==========");

    let address = ask_required("監聽 IP:PORT：")?;
    let output_dir = choose_path(true)?;
    let key_path = expand_tilde(&ask_required("PSK 檔案路徑：")?);
    let filename = ask_required("接收後儲存檔名：")?;

    safe_filename(&filename)?;

    println!();
    println!("監聽地址：{address}");
    println!("接收目錄：{}", output_dir.display());
    println!("儲存檔名：{filename}");

    let confirm = read_input("開始監聽？(Y/n)：")?;

    if confirm.eq_ignore_ascii_case("n") {
        println!("已取消接收。");
        return Ok(());
    }

    receive(&address, &output_dir, &key_path, &filename)
}

fn select_cp2102(manager: &HardwareManager) -> Result<sdt_hardware::HardwareHandle> {
    let report = manager.discover();

    if report.has_errors() {
        eprintln!("部分 Provider 掃描失敗：{} 個錯誤", report.errors.len());
    }

    let devices: Vec<_> = report
        .discovered_devices
        .into_iter()
        .filter(|item| matches!(item.device().class, sdt_hardware::DeviceClass::Usb))
        .collect();

    if devices.is_empty() {
        return Err("沒有找到 USB 裝置，請確認 Provider、USB 權限及連線。".into());
    }

    println!("\\n可用的 USB 裝置：");
    for (index, item) in devices.iter().enumerate() {
        let device = item.device();
        println!(
            "{}. {} | Provider: {}",
            index + 1,
            device.name,
            item.provider_id()
        );
    }

    let selected = ask_required("選擇裝置編號：")?.parse::<usize>()?;
    let discovered = devices
        .get(selected.checked_sub(1).ok_or("無效的裝置編號")?)
        .ok_or("無效的裝置編號")?;

    let mut handle = manager.open_discovered(discovered)?;

    let (vendor_id, product_id) = {
        let usb = handle.usb_device().ok_or("裝置不支援 USB Device API")?;

        let descriptor = usb.descriptor();
        (descriptor.vendor_id, descriptor.product_id)
    };

    if vendor_id != CP2102_VENDOR_ID || product_id != CP2102_PRODUCT_ID {
        let _ = handle.close();

        return Err(format!(
            "選取的裝置不是 CP2102（實際 VID:{vendor_id:04X} PID:{product_id:04X}）"
        )
        .into());
    }

    println!("已確認 CP2102：VID:{vendor_id:04X} PID:{product_id:04X}");

    Ok(handle)
}

fn open_optical_adapter(manager: &HardwareManager) -> Result<OpticalAdapter> {
    let handle = select_cp2102(manager)?;
    let adapter = OpticalAdapter::new(handle, UartConfig::default())?;

    println!("CP2102 已開啟，UART：2400 8N1");
    Ok(adapter)
}

fn interactive_optical_send(manager: Option<&mut HardwareManager>) -> Result<()> {
    let manager = manager.ok_or(
        "尚未注入 HardwareManager。請由平台 Runtime 註冊 Hardware Provider 後呼叫 run_with_hardware_manager()。"
    )?;

    println!();
    println!("========== Optical Sender ==========");

    let address = ask_required("Receiver IP:PORT：")?;
    let source = choose_path(false)?;
    let key_path = expand_tilde(&ask_required("PSK 檔案路徑：")?);

    if !key_path.is_file() {
        return Err("PSK 檔案不存在".into());
    }

    let confirm = read_input("開始傳送？(Y/n)：")?;
    if confirm.eq_ignore_ascii_case("n") {
        println!("已取消傳送。");
        return Ok(());
    }

    let mut adapter = open_optical_adapter(manager)?;
    let transfer = send_optical_with_backend(&address, &source, &key_path, &mut adapter);
    let cleanup = adapter.close();

    transfer?;
    cleanup?;
    println!("光學硬體已關閉。");
    Ok(())
}

fn interactive_optical_receive(manager: Option<&mut HardwareManager>) -> Result<()> {
    let manager = manager.ok_or(
        "尚未注入 HardwareManager。請由平台 Runtime 註冊 Hardware Provider 後呼叫 run_with_hardware_manager()。"
    )?;

    println!();
    println!("========== Optical Receiver ==========");

    let address = ask_required("監聽 IP:PORT：")?;
    let output_dir = choose_path(true)?;
    let key_path = expand_tilde(&ask_required("PSK 檔案路徑：")?);
    let filename = ask_required("接收後儲存檔名：")?;
    safe_filename(&filename)?;

    if !key_path.is_file() {
        return Err("PSK 檔案不存在".into());
    }

    let listener = TcpListener::bind(&address)?;
    println!("Secure TCP 控制通道：{}", listener.local_addr()?);

    let confirm = read_input("開始監聽？(Y/n)：")?;
    if confirm.eq_ignore_ascii_case("n") {
        println!("已取消接收。");
        return Ok(());
    }

    let mut adapter = open_optical_adapter(manager)?;
    let transfer =
        receive_optical_with_backend(listener, &output_dir, &key_path, &filename, &mut adapter);
    let cleanup = adapter.close();

    transfer?;
    cleanup?;
    println!("光學硬體已關閉。");
    Ok(())
}

fn interactive_optical_simulation() -> Result<()> {
    println!();
    println!("========== Optical Simulation Test ==========");

    let source = choose_path(false)?;
    let output_dir = choose_path(true)?;
    let key_path = expand_tilde(&ask_required("PSK 檔案路徑：")?);
    let filename = ask_required("接收後儲存檔名：")?;

    safe_filename(&filename)?;

    if !key_path.is_file() {
        return Err("PSK 檔案不存在或不是一般檔案".into());
    }

    let destination = output_dir.join(&filename);
    if destination.exists() {
        return Err("目的檔案已存在，拒絕覆蓋".into());
    }

    println!();
    println!("來源檔案：{}", source.display());
    println!("接收目錄：{}", output_dir.display());
    println!("儲存檔名：{filename}");
    println!("PSK 檔案：{}", key_path.display());
    println!("資料通道：Simulated Optical");
    println!("控制通道：localhost Secure TCP");
    println!("注意：這是軟體模擬，不代表實體光學硬體已連接。");

    let confirm = read_input("開始模擬測試？(Y/n)：")?;
    if confirm.eq_ignore_ascii_case("n") {
        println!("已取消模擬測試。");
        return Ok(());
    }

    optical_simulation_test(&source, &output_dir, &key_path, &filename)
}

fn pause() -> Result<()> {
    let _ = read_input("\n按 Enter 返回主選單...");
    Ok(())
}

fn interactive_menu(manager: Option<&mut HardwareManager>) -> Result<()> {
    let mut manager = manager;
    loop {
        println!();
        println!("========================================");
        println!("       SDT - Secure Data Transmission");
        println!("========================================");
        println!("  1. TCP Sender");
        println!("  2. TCP Receiver");
        println!("  3. Optical Sender");
        println!("  4. Optical Receiver");
        println!("  5. Optical Simulation Test");
        println!("  0. Exit");
        println!("========================================");

        match read_input("請選擇功能：")?.as_str() {
            "1" => {
                if let Err(error) = interactive_send() {
                    eprintln!("\nTCP 傳送失敗：{error}");
                }
                pause()?;
            }
            "2" => {
                if let Err(error) = interactive_receive() {
                    eprintln!("\nTCP 接收失敗：{error}");
                }
                pause()?;
            }
            "3" => {
                if let Err(error) = interactive_optical_send(manager.as_deref_mut()) {
                    eprintln!("\nOptical Sender：{error}");
                }
                pause()?;
            }
            "4" => {
                if let Err(error) = interactive_optical_receive(manager.as_deref_mut()) {
                    eprintln!("\nOptical Receiver：{error}");
                }
                pause()?;
            }
            "5" => {
                if let Err(error) = interactive_optical_simulation() {
                    eprintln!("\nOptical Simulation 失敗：{error}");
                }
                pause()?;
            }
            "0" => {
                println!("SDT 已結束。");
                return Ok(());
            }
            _ => println!("無效的選擇，請重新輸入。"),
        }
    }
}

// ------------------------------------------------------------
// Command-line compatibility
// ------------------------------------------------------------

fn print_usage(program: &str) {
    eprintln!(
        "SDT - Secure Data Transmission\n\
         \n\
         使用方式：\n\
         \n\
         互動模式：\n\
           {program}\n\
         \n\
         Sender：\n\
           {program} send <IP:PORT> <來源檔案> <PSK檔案>\n\
         \n\
         Receiver：\n\
           {program} receive <監聽IP:PORT> <接收目錄> <PSK檔案> <儲存檔名>\n\
         \n\
         PSK 檔案必須剛好包含 32 bytes。"
    );
}

/// Run the interactive CLI with a platform-provided hardware manager.
pub fn run_with_hardware_manager(manager: &mut HardwareManager) -> Result<()> {
    interactive_menu(Some(manager))
}

pub fn run() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    let program = args.first().map(String::as_str).unwrap_or("sdt-cli");

    if args.len() == 1 {
        return interactive_menu(None);
    }

    match args.get(1).map(String::as_str) {
        Some("send") if args.len() == 5 => send(&args[2], Path::new(&args[3]), Path::new(&args[4])),

        Some("receive") if args.len() == 6 => {
            receive(&args[2], Path::new(&args[3]), Path::new(&args[4]), &args[5])
        }

        _ => {
            print_usage(program);
            Err("參數錯誤".into())
        }
    }
}

/// Start the CLI with the Android/Termux USB hardware provider.
#[cfg(feature = "termux-provider")]
pub fn run_termux() -> Result<()> {
    use sdt_hardware_provider_android::{AndroidHardwareProvider, TermuxUsbBackend};

    let bridge_path = std::env::var_os("SDT_USB_BRIDGE_PATH")
        .map(PathBuf::from)
        .ok_or("缺少 SDT_USB_BRIDGE_PATH，請設定 sdt-usb-bridge 執行檔路徑。")?;

    if !bridge_path.is_file() {
        return Err(format!("USB Bridge 執行檔不存在：{}", bridge_path.display()).into());
    }

    let backend = TermuxUsbBackend::new()?.with_bridge_path(bridge_path);

    let provider = AndroidHardwareProvider::new(backend);

    let mut manager = HardwareManager::new();
    manager.register(provider)?;

    run_with_hardware_manager(&mut manager)
}
