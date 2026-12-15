//! Cross-platform GitManager UI and core-service supervision.
//!
//! crash_helper supervises the desktop UI and independently starts/restarts
//! gitmanager.server. The service is always launched outside the UI's
//! kill-on-close process job and communicates over authenticated local IPC.

use fs2::FileExt;
use interprocess::local_socket::{
	GenericFilePath,
	ListenerOptions,
};
#[cfg(unix)]
use interprocess::local_socket::{
	prelude::*,
	ConnectOptions,
	Listener,
	ListenerNonblockingMode,
	Stream as LocalSocketStream,
};
use interprocess::ConnectWaitMode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(windows)]
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[cfg(windows)]
mod windows_process;
#[cfg(feature = "provider-sync")]
mod provider_sync;
#[cfg(feature = "task-manager")]
mod process_utils;
#[cfg(feature = "task-manager")]
mod task_manager;
#[cfg(feature = "task-manager")]
pub use task_manager::{EnqueueTaskRequest, TaskManagerSnapshot};

#[cfg(windows)]
type ProcessContainment = windows_process::ProcessContainment;

#[cfg(not(windows))]
struct ProcessContainment;

const DATA_ROOT: &str = "kastrick's_software";
const ENDPOINT_FILE: &str = "service-control.json";
const UI_CONNECTION_FILE: &str = "service-ui.json";
const SUSPENSION_FILE: &str = "service-suspension.json";
const LOCK_FILE: &str = "service-control.lock";
const SERVICE_SUPERVISOR_LOCK_FILE: &str = "service-supervisor.lock";
const SERVICE_SHUTDOWN_FILE: &str = "service-shutdown.requested";
const DEFAULT_SUSPENSION_SECONDS: u64 = 120;
const MIN_SUSPENSION_SECONDS: u64 = 15;
const MAX_SUSPENSION_SECONDS: u64 = 600;
const UI_STARTUP_GRACE: Duration = Duration::from_secs(90);
const UI_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(15);
const UI_RECOVERY_GRACE: Duration = Duration::from_secs(15);
const SUPERVISOR_POLL: Duration = Duration::from_millis(400);
const MAX_MESSAGE_BYTES: u64 = 8 * 1024 * 1024;
pub const SERVICE_PROTOCOL_VERSION: u32 = 8;
pub const SERVICE_BUILD_SHA: &str = env!("GITMANAGER_BUILD_SHA");
const MAX_CONCURRENT_SERVICE_REQUESTS: usize = 32;
pub const SERVICE_GENERATION: u32 = 9;

// Set only by this process's Status probe. On Windows, the kernel-reported
// named-pipe server PID remains available even if the peer closes before
// completing its response frame.
#[cfg(windows)]
static LAST_SERVICE_CONTROL_PEER_PID: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
static WINDOWS_IPC_RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();

#[cfg(unix)]
struct UnixServiceClient {
    endpoint_name: String,
    token: String,
    next_request_id: u64,
    stream: LocalSocketStream,
}

#[cfg(unix)]
static UNIX_SERVICE_CLIENT: OnceLock<Mutex<Option<UnixServiceClient>>> = OnceLock::new();

#[cfg(windows)]
type WindowsServicePipe =
    interprocess::os::windows::named_pipe::tokio::DuplexPipeStream<
        interprocess::os::windows::named_pipe::pipe_mode::Bytes,
    >;

#[cfg(windows)]
struct WindowsServiceClient {
    endpoint_name: String,
    token: String,
    next_request_id: u64,
    server_pid: u32,
    pipe: WindowsServicePipe,
}

#[cfg(windows)]
static WINDOWS_SERVICE_CLIENT: OnceLock<tokio::sync::Mutex<Option<WindowsServiceClient>>> =
    OnceLock::new();

#[derive(Clone, Serialize, Deserialize)]
struct Endpoint {
    version: u32,
    /// Current protocol: a per-user Named Pipe (Windows) or Unix socket path.
    #[serde(default)]
    name: String,
    /// Legacy protocol v1-v3: loopback TCP address used only for status negotiation.
    #[serde(default)]
    address: String,
    token: String,
}

fn service_socket_identity(data_dir: &Path) -> u64 {
    let identity = data_dir.to_string_lossy();
    let mut hash = 0xcbf29ce484222325u64;
    for byte in identity.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Stable per-user local socket name. The hashed identity derives from the
/// per-user GitManager data directory, not from a globally shared pipe name.
fn service_socket_name(data_dir: &Path) -> (String, Option<PathBuf>) {
    let identity = service_socket_identity(data_dir);
    #[cfg(windows)]
    {
        (format!(r"\\.\pipe\kastrick-gitmanager-{identity:016x}"), None)
    }
    #[cfg(unix)]
    {
        // Keep the UDS path short enough for sockaddr_un::sun_path on macOS.
        // A private parent directory prevents other users from reaching the
        // socket even on systems where socket chmod is not supported.
        let socket_directory = PathBuf::from("/tmp")
            .join(format!("kastrick-gitmanager-{identity:016x}"));
        let socket_path = socket_directory.join("service.sock");
        (
            socket_path.to_string_lossy().to_string(),
            Some(socket_directory),
        )
    }
}

fn prepare_service_socket_directory(directory: &Path) -> Result<(), String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create the private service socket directory: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("Could not restrict service socket directory permissions: {error}"))?;
    }
    Ok(())
}

/// Resolves the current process user's Windows SID string (e.g. `S-1-5-21-...`)
/// so the Named Pipe DACL explicitly allows the interactive user's UI to talk
/// to the service even across UAC elevation boundaries on Windows 7–11.
#[cfg(windows)]
fn current_windows_user_sid() -> Option<String> {
	use std::ffi::c_void;
	use std::os::windows::ffi::OsStringExt;

	const TOKEN_QUERY: u32 = 0x0008;
	const TOKEN_USER_CLASS: u32 = 1;

	#[repr(C)]
	struct SidAndAttributes {
		sid: *mut c_void,
		attributes: u32,
	}

	#[link(name = "kernel32")]
	extern "system" {
		fn GetCurrentProcess() -> *mut c_void;
		fn CloseHandle(handle: *mut c_void) -> i32;
		fn LocalFree(mem: *mut c_void) -> *mut c_void;
	}

	#[link(name = "advapi32")]
	extern "system" {
		fn OpenProcessToken(
			process_handle: *mut c_void,
			desired_access: u32,
			token_handle: *mut *mut c_void,
		) -> i32;
		fn GetTokenInformation(
			token_handle: *mut c_void,
			token_information_class: u32,
			token_information: *mut c_void,
			token_information_length: u32,
			return_length: *mut u32,
		) -> i32;
		fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;
	}

	let mut token: *mut c_void = std::ptr::null_mut();
	if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
		return None;
	}

	let mut needed: u32 = 0;
	unsafe {
		let _ = GetTokenInformation(
			token,
			TOKEN_USER_CLASS,
			std::ptr::null_mut(),
			0,
			&mut needed,
		);
	}
	if needed == 0 {
		unsafe { let _ = CloseHandle(token); }
		return None;
	}

	let mut buffer = vec![0u8; needed as usize];
	let ok = unsafe {
		GetTokenInformation(
			token,
			TOKEN_USER_CLASS,
			buffer.as_mut_ptr().cast::<c_void>(),
			needed,
			&mut needed,
		)
	};
	unsafe { let _ = CloseHandle(token); }
	if ok == 0 {
		return None;
	}

	let user = unsafe { &*(buffer.as_ptr().cast::<SidAndAttributes>()) };
	let mut wide_ptr: *mut u16 = std::ptr::null_mut();
	if unsafe { ConvertSidToStringSidW(user.sid, &mut wide_ptr) } == 0 || wide_ptr.is_null() {
		return None;
	}

	let mut len = 0usize;
	unsafe {
		while *wide_ptr.add(len) != 0 {
			len += 1;
		}
		let slice = std::slice::from_raw_parts(wide_ptr, len);
		let sid_string = std::ffi::OsString::from_wide(slice)
			.to_string_lossy()
			.into_owned();
		let _ = LocalFree(wide_ptr.cast::<c_void>());
		Some(sid_string)
	}
}

/// Builds a strict per-user Windows SDDL granting access to the current user
/// SID (including across UAC elevation), Local System, and Administrators.
#[cfg(windows)]
fn windows_service_pipe_sddl() -> String {
	match current_windows_user_sid() {
		Some(sid) if sid.starts_with("S-1-") => {
			format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)(A;;GA;;;BA)")
		}
		_ => "D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)".to_string(),
	}
}

#[cfg(windows)]
fn bind_windows_tokio_listener(
	name: &str,
) -> io::Result<interprocess::local_socket::tokio::Listener> {
	use interprocess::local_socket::tokio::prelude::*;
	use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
	use interprocess::os::windows::security_descriptor::SecurityDescriptor;
	use widestring::U16CString;

	let local_name = name.to_fs_name::<GenericFilePath>()?;
	let sddl_text = windows_service_pipe_sddl();
	let sddl = U16CString::from_str(&sddl_text)
		.map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
	let descriptor = SecurityDescriptor::deserialize(&sddl)?;
	ListenerOptions::new()
		.name(local_name)
		.security_descriptor(descriptor)
		.create_tokio()
}

#[cfg(unix)]
fn bind_service_local_listener(name: &str) -> io::Result<Listener> {
	use interprocess::os::unix::local_socket::ListenerOptionsExt as _;

	let local_name = name.to_fs_name::<GenericFilePath>()?;
	ListenerOptions::new()
		.name(local_name)
		.nonblocking(ListenerNonblockingMode::Accept)
		.mode(0o600)
		.create_sync()
}

#[cfg(unix)]
fn connect_service_local_socket(name: &str, timeout: Duration) -> io::Result<LocalSocketStream> {
    let local_name = name.to_fs_name::<GenericFilePath>()?;
    ConnectOptions::new()
        .name(local_name)
        .wait_mode(ConnectWaitMode::Timeout(timeout))
        .connect_sync()
}

#[allow(dead_code)]
fn write_service_frame(stream: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    if payload.is_empty() || payload.len() as u64 >= MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Service IPC frame is empty or exceeds the message limit",
        ));
    }
    let length = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Service IPC frame is too large"))?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(payload)?;
    stream.flush()
}

#[allow(dead_code)]
fn read_service_frame(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as u64;
    if length == 0 || length >= MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Service IPC frame has an invalid length",
        ));
    }
    let mut payload = vec![0u8; length as usize];
    stream.read_exact(&mut payload)?;
    Ok(payload)
}

/// Read an exact byte count from a nonblocking stream without losing partial data.
/// Windows named pipes do not implement socket receive timeouts, so callers enable
/// nonblocking mode and use this deadline-aware loop instead.
#[allow(dead_code)]
fn read_exact_with_deadline(
    reader: &mut impl Read,
    buffer: &mut [u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut offset = 0;
    while offset < buffer.len() {
        match reader.read(&mut buffer[offset..]) {
            Ok(0) => {
                // On Windows, interprocess implements nonblocking named pipes
                // with PIPE_NOWAIT. ERROR_NO_DATA (232) can be surfaced by the
                // byte-stream Read implementation as Ok(0), even though the
                // peer is still connected and has not written the next bytes.
                // Treat zero bytes as "not ready yet" and keep the deadline;
                // otherwise the client drops a healthy pipe before the service
                // gets a chance to write its response.
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Service IPC receive deadline expired while waiting for pipe data",
                    ));
                }
                thread::sleep(Duration::from_millis(2));
            }
            Ok(read) => offset += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Service IPC receive deadline expired",
                    ));
                }
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Send all bytes through a nonblocking stream until the complete write or deadline.
#[allow(dead_code)]
fn write_all_with_deadline(
    writer: &mut impl Write,
    buffer: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut offset = 0;
    while offset < buffer.len() {
        match writer.write(&buffer[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Service IPC stream accepted zero bytes",
                ));
            }
            Ok(written) => offset += written,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Service IPC send deadline expired",
                    ));
                }
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn read_service_frame_with_timeout(
    stream: &mut impl Read,
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut header = [0u8; 4];
    read_exact_with_deadline(stream, &mut header, deadline)?;
    let length = u32::from_be_bytes(header) as u64;
    if length == 0 || length >= MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Service IPC frame has an invalid length",
        ));
    }
    let mut payload = vec![0u8; length as usize];
    read_exact_with_deadline(stream, &mut payload, deadline)?;
    Ok(payload)
}

#[allow(dead_code)]
fn write_service_frame_with_timeout(
    stream: &mut impl Write,
    payload: &[u8],
    timeout: Duration,
) -> io::Result<()> {
    if payload.is_empty() || payload.len() as u64 >= MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Service IPC frame is empty or exceeds the message limit",
        ));
    }
    let length = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Service IPC frame is too large"))?;
    let deadline = Instant::now() + timeout;
    write_all_with_deadline(stream, &length.to_be_bytes(), deadline)?;
    write_all_with_deadline(stream, payload, deadline)?;
    stream.flush()
}

/// Windows client transport using overlapped named-pipe I/O.
///
/// PIPE_NOWAIT is not an asynchronous-I/O mechanism: an empty read can be
/// surfaced as zero bytes before the service has replied. Tokio's named-pipe
/// adapter uses the kernel's overlapped completion notifications instead.
#[cfg(windows)]
fn windows_ipc_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    match WINDOWS_IPC_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| format!("Could not initialize the Windows IPC runtime: {error}"))
    }) {
        Ok(runtime) => Ok(runtime),
        Err(error) => Err(error.clone()),
    }
}

#[cfg(windows)]
fn send_windows_service_frame(
    pipe_name: &str,
    payload: &[u8],
    connect_timeout: Duration,
    read_timeout: Duration,
    record_peer_pid: bool,
) -> Result<(Vec<u8>, u32), String> {
    use interprocess::os::windows::named_pipe::{pipe_mode, tokio::DuplexPipeStream};

    if payload.is_empty() || payload.len() as u64 >= MAX_MESSAGE_BYTES {
        return Err("Service IPC frame is empty or exceeds the message limit".to_string());
    }
    let length = u32::try_from(payload.len())
        .map_err(|_| "Service IPC frame is too large".to_string())?;
    let mut frame = Vec::with_capacity(payload.len() + 4);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(payload);

    let runtime = windows_ipc_runtime()?;
    let pipe_name = pipe_name.to_string();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);

    runtime.spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::time::timeout;

        let result = async {
            let mut pipe = timeout(
                connect_timeout,
                DuplexPipeStream::<pipe_mode::Bytes>::connect_by_path_with_wait_mode(
                    pipe_name.as_str(),
                    ConnectWaitMode::Timeout(connect_timeout),
                ),
            )
            .await
            .map_err(|_| "Timed out connecting to the GitManager service pipe".to_string())?
            .map_err(|error| format!("Could not connect to GitManager service pipe: {error}"))?;

            let server_pid = pipe
                .server_process_id()
                .map_err(|error| format!("Could not identify the GitManager pipe server PID: {error}"))?;
            if record_peer_pid {
                // Capture identity before framing or response reads: even a
                // broken response must still leave a trustworthy recovery PID.
                LAST_SERVICE_CONTROL_PEER_PID.store(server_pid, Ordering::Release);
            }

            timeout(Duration::from_secs(15), async {
                pipe.write_all(&frame).await?;
                pipe.flush().await
            })
            .await
            .map_err(|_| "Timed out sending the GitManager service request".to_string())?
            .map_err(|error| format!("Could not send GitManager service request: {error}"))?;

            let response = timeout(read_timeout, async {
                let mut header = [0u8; 4];
                pipe.read_exact(&mut header).await?;
                let response_length = u32::from_be_bytes(header) as u64;
                if response_length == 0 || response_length >= MAX_MESSAGE_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Service IPC response frame has an invalid length",
                    ));
                }
                let mut response = vec![0u8; response_length as usize];
                pipe.read_exact(&mut response).await?;
                Ok::<Vec<u8>, io::Error>(response)
            })
            .await
            .map_err(|_| format!(
                "Timed out waiting {} seconds for the GitManager service response",
                read_timeout.as_secs()
            ))?
            .map_err(|error| format!("Could not read GitManager service response: {error}"))?;

            Ok::<(Vec<u8>, u32), String>((response, server_pid))
        }
        .await;

        let _ = sender.send(result);
    });

    let maximum_wait = connect_timeout + Duration::from_secs(17) + read_timeout;
    receiver
        .recv_timeout(maximum_wait)
        .map_err(|error| format!("Windows IPC worker did not complete: {error:?}"))?
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum ServiceCommand {
    Status,
    Shutdown,
    Suspend { seconds: u64 },
    Resume,
    RequestScan,
    RequestRemoteCheck,
    LoadAccounts,
    SaveAccount { payload: serde_json::Value },
    InspectRepository { repo_path: String },
    Repo { query: serde_json::Value },
    LoadCommitHistory {
        repo_path: String,
        offset: usize,
        limit: usize,
        branch_filter: Option<String>,
        search_query: Option<String>,
    },
    GetCommitDetails { repo_path: String, oid: String },
    ListRepositoryFiles {
        repo_path: String,
        relative_path: Option<String>,
        source: String,
        branch: Option<String>,
    },
    GetRepositoryItemProperties { repo_path: String, relative_path: String },
    ReadRepositoryFile {
        repo_path: String,
        relative_path: String,
        source: String,
        branch: Option<String>,
    },
    SaveConflictResolution { repo_path: String, relative_path: String, content: String },
    PreviewRepositoryPull { repo_path: String },
    GetRepositoryChanges { repo_path: String },
    ReadRepositoryFileDiff { repo_path: String, relative_path: String, staged: bool },
    FetchRepositoryRemote { repo_path: String, remote_name: String },
    StageRepositoryPaths { repo_path: String, paths: Vec<String> },
    UnstageRepositoryPaths { repo_path: String, paths: Vec<String> },
    PreviewRepositoryCommit { repo_path: String },
    CreateRepositoryCommit { repo_path: String, message: String, expected_index_tree: String },
    DeleteRepositoryPath { repo_path: String, relative_path: String },
    PrepareAndPullRepositoryUpdate {
        repo_path: String,
        expected_branch: String,
        expected_local_oid: String,
        expected_remote_oid: String,
        expected_status_token: String,
        mode: String,
        stage_paths: Vec<String>,
        commit_message: String,
    },
    ListLocalRepositoryBranches { repo_path: String },
    SwitchRepositoryBranch { repo_path: String, branch_name: String },
    ListNotifications,
    MarkNotificationRead { id: String },
    DismissNotification { id: String },
    MarkAllNotificationsRead,
    LoadAppPreferences,
    SaveAppPreferences { payload: serde_json::Value },
    GetRepositoryIndexGeneration,
    LoadIndexedRepositories { filter_mode: String },
    #[cfg(all(feature = "account-storage", feature = "repository-data", feature = "notification-storage", feature = "preferences-storage", feature = "task-manager"))]
    LoadWorkspaceSnapshot,
    LoadRepositoryPreferences { repo_path: String, repo_id: Option<String> },
    SaveRepositoryPreferences { repo_path: String, payload: serde_json::Value },
    CaptureRepositoryArchive { repo_path: String, kind: String, archive_root: Option<String> },
    ListRepositoryArchives { repo_path: String, kind: Option<String>, archive_root: Option<String> },
    RestoreRepositoryArchive {
        repo_path: String,
        destination_path: String,
        snapshot_id: String,
        kind: String,
        archive_root: Option<String>,
        confirm_replace: bool,
    },
    GetArchiveCloudStorageInfo { archive_root: String },
    ConfigureArchiveCloudStorage { archive_root: String, provider_json: String },
    DisableArchiveCloudStorage { archive_root: String },
    SyncArchiveCloudStorage { archive_root: String },
    #[serde(rename = "detect_github_identity")]
    DetectGitHubIdentity,
    ConnectGitAccount { payload: serde_json::Value },
    #[cfg(feature = "task-manager")]
    GetTaskManagerSnapshot,
    #[cfg(feature = "task-manager")]
    EnqueueRepoTask { payload: serde_json::Value },
    #[cfg(feature = "task-manager")]
    CancelRepoTask { task_id: u64 },
    #[cfg(feature = "task-manager")]
    ReorderRepoTask { repo_key: String, task_id: u64 },
    #[cfg(feature = "task-manager")]
    SetTaskQueuePaused { paused: bool },
    #[cfg(feature = "task-manager")]
    RevertHistoryTask { task_id: u64 },
    #[cfg(feature = "task-manager")]
    RedoHistoryTask { task_id: u64 },
}

#[derive(Clone, Serialize, Deserialize)]
struct ServiceRequest {
    token: String,
    command: ServiceCommand,
}

#[derive(Serialize, Deserialize)]
struct ServiceSessionRequest {
    request_id: u64,
    request: ServiceRequest,
}

#[derive(Serialize, Deserialize)]
struct ServiceSessionResponse {
    request_id: u64,
    response: ServiceResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServiceStatus {
    pub suspended: bool,
    pub remaining_seconds: u64,
    pub message: String,
    /// Missing in legacy workers; zero identifies the pre-core-service process.
    #[serde(default)]
    pub service_generation: u32,
    #[serde(default)]
    pub process_id: u32,
    #[serde(default)]
    pub protocol_version: u32,
    /// True while an immediate or scheduled remote check is queued.
    #[serde(default)]
    pub remote_check_pending: bool,
    /// True while the service is querying remote refs and publishing results.
    #[serde(default)]
    pub remote_check_running: bool,
    /// True while the service is walking the configured repository roots.
    #[serde(default)]
    pub indexing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ServiceResponse {
    ok: bool,
    status: ServiceStatus,
    error: Option<String>,
    #[serde(default)]
    data: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SuspensionRecord {
    suspended_until_unix_ms: Option<u64>,
}

struct ServiceState {
    suspended_until: Mutex<Option<SystemTime>>,
    persistence_path: PathBuf,
}

fn read_suspension_record(path: &Path) -> Option<Option<SystemTime>> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() > MAX_MESSAGE_BYTES as usize {
        return Some(None);
    }
    let record: SuspensionRecord = serde_json::from_slice(&bytes).ok()?;
    Some(record.suspended_until_unix_ms.and_then(|milliseconds| {
        UNIX_EPOCH.checked_add(Duration::from_millis(milliseconds))
    }))
}

fn deadline_to_unix_ms(until: SystemTime) -> std::io::Result<u64> {
    let milliseconds = until
        .duration_since(UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_millis();
    milliseconds
        .try_into()
        .map_err(|_| std::io::Error::other("Suspension deadline is out of range."))
}

impl ServiceState {
    fn load(persistence_path: PathBuf) -> Self {
        let now = SystemTime::now();
        let maximum_deadline = now + Duration::from_secs(MAX_SUSPENSION_SECONDS);
        let suspended_until = read_suspension_record(&persistence_path)
            .flatten()
            .filter(|deadline| *deadline > now)
            .map(|deadline| deadline.min(maximum_deadline));

        Self {
            suspended_until: Mutex::new(suspended_until),
            persistence_path,
        }
    }

    fn persist_locked(&self, deadline: Option<SystemTime>) -> std::io::Result<()> {
        let record = SuspensionRecord {
            suspended_until_unix_ms: deadline.map(deadline_to_unix_ms).transpose()?,
        };
        write_private_json(&self.persistence_path, &record)
    }

    fn status(&self, message: impl Into<String>) -> ServiceStatus {
        let now = SystemTime::now();
        let mut deadline = self.suspended_until.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // The helper can queue a suspend/resume request while this service is
        // starting or its IPC endpoint is briefly unavailable. Re-read the
        // tiny state file so a running service observes those external changes.
        if let Some(persisted_deadline) = read_suspension_record(&self.persistence_path) {
            *deadline = persisted_deadline
                .filter(|until| *until > now)
                .map(|until| until.min(now + Duration::from_secs(MAX_SUSPENSION_SECONDS)));
        }

        if deadline.as_ref().is_some_and(|until| *until <= now) {
            *deadline = None;
            let _ = self.persist_locked(None);
        }

        let remaining = deadline
            .as_ref()
            .and_then(|until| (*until).duration_since(now).ok())
            .map(|duration| duration.as_secs().max(1))
            .unwrap_or(0);

        ServiceStatus {
            suspended: remaining > 0,
            remaining_seconds: remaining,
            message: message.into(),
            service_generation: SERVICE_GENERATION,
            process_id: std::process::id(),
            protocol_version: SERVICE_PROTOCOL_VERSION,
            remote_check_pending: false,
            remote_check_running: false,
            indexing: false,
        }
    }

    fn suspend(&self, seconds: u64) -> ServiceStatus {
        let seconds = seconds.clamp(MIN_SUSPENSION_SECONDS, MAX_SUSPENSION_SECONDS);
        let until = SystemTime::now() + Duration::from_secs(seconds);
        let mut deadline = self.suspended_until.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *deadline = Some(until);

        let message = match self.persist_locked(Some(until)) {
            Ok(()) => format!("Background work suspended for {seconds} seconds"),
            Err(error) => format!(
                "Background work suspended for {seconds} seconds, but its restart-recovery timer could not be saved: {error}"
            ),
        };
        drop(deadline);
        self.status(message)
    }

    fn resume(&self) -> ServiceStatus {
        let mut deadline = self.suspended_until.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *deadline = None;
        let message = match self.persist_locked(None) {
            Ok(()) => "Background service active".to_string(),
            Err(error) => format!(
                "Background service resumed, but its saved suspension state could not be cleared: {error}"
            ),
        };
        drop(deadline);
        self.status(message)
    }

    fn is_suspended(&self) -> bool {
        self.status("status").suspended
    }
}
struct ActiveServiceRequest(Arc<AtomicUsize>);

impl ActiveServiceRequest {
    fn begin(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(counter))
    }
}

impl Drop for ActiveServiceRequest {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Owns the service-control listener and single-instance lock for the service lifetime.
pub struct ServiceControlServer {
    state: Arc<ServiceState>,
    running: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    endpoint_path: PathBuf,
    socket_directory: Option<PathBuf>,
    scan_requested: Arc<AtomicBool>,
    remote_check_requested: Arc<AtomicBool>,
    remote_check_running: Arc<AtomicBool>,
    indexing: Arc<AtomicBool>,
    shutdown_requested: Arc<AtomicBool>,
    active_requests: Arc<AtomicUsize>,
    _lock_file: File,
}

impl ServiceControlServer {
    /// Suspension is cooperative: callers stop scheduling work while this is true.
    /// The deadline is checked on every call, so it expires without a UI reconnecting.
    pub fn is_suspended(&self) -> bool {
        self.state.is_suspended()
    }

    pub fn status(&self) -> ServiceStatus {
        let mut status = self.state.status("GitManager core service status");
        status.remote_check_pending = self.remote_check_pending();
        status.remote_check_running = self.remote_check_running();
        status.indexing = self.indexing();
        status
    }

    /// Returns true once per queued repository-index refresh request.
    pub fn take_scan_request(&self) -> bool {
        self.scan_requested.swap(false, Ordering::AcqRel)
    }

    /// Allows the service loop to wake early without consuming a request.
    pub fn scan_request_pending(&self) -> bool {
        self.scan_requested.load(Ordering::Acquire)
    }

    /// Returns true once per queued immediate remote-update check.
    pub fn take_remote_check_request(&self) -> bool {
        self.remote_check_requested.swap(false, Ordering::AcqRel)
    }

    /// Allows the service loop to wake early when the UI requests a remote check.
    pub fn remote_check_pending(&self) -> bool {
        self.remote_check_requested.load(Ordering::Acquire)
    }

    pub fn set_remote_check_running(&self, running: bool) {
        self.remote_check_running.store(running, Ordering::Release);
    }

    pub fn remote_check_running(&self) -> bool {
        self.remote_check_running.load(Ordering::Acquire)
    }

    pub fn set_indexing(&self, indexing: bool) {
        self.indexing.store(indexing, Ordering::Release);
    }

    pub fn indexing(&self) -> bool {
        self.indexing.load(Ordering::Acquire)
    }

    /// True after an authenticated shutdown response was written to the client.
    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::Acquire)
    }

    /// Active IPC handlers include the shutdown acknowledgement until it returns.
    pub fn active_request_count(&self) -> usize {
        self.active_requests.load(Ordering::Acquire)
    }
}

impl Drop for ServiceControlServer {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = fs::remove_file(&self.endpoint_path);
        if let Some(directory) = &self.socket_directory {
            let _ = fs::remove_file(directory.join("service.sock"));
            let _ = fs::remove_dir(directory);
        }
    }
}

fn reserve_service_request_slot(active: &AtomicUsize) -> bool {
    loop {
        let current = active.load(Ordering::Acquire);
        if current >= MAX_CONCURRENT_SERVICE_REQUESTS {
            return false;
        }
        if active.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ).is_ok() {
            return true;
        }
    }
}

/// Starts a per-user Named Pipe (Windows) or Unix Domain Socket protected by a random token.
pub fn start_service_control_server() -> Result<ServiceControlServer, String> {
    let data_dir = gitmanager_data_dir()?;
    fs::create_dir_all(&data_dir)
        .map_err(|error| format!("Could not create service state directory: {error}"))?;

    let lock_path = data_dir.join(LOCK_FILE);
    let mut lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|error| format!("Could not open service ownership lock: {error}"))?;
    lock_file.try_lock_exclusive()
        .map_err(|_| "Another GitManager background service instance already owns the service lock.".to_string())?;
    lock_file.set_len(0)
        .and_then(|_| lock_file.write_all(format!("{}", std::process::id()).as_bytes()))
        .and_then(|_| lock_file.sync_all())
        .map_err(|error| format!("Could not publish the service lock owner PID: {error}"))?;

    let (socket_name, socket_directory) = service_socket_name(&data_dir);
    if let Some(directory) = &socket_directory {
        prepare_service_socket_directory(directory)?;
    }
	#[cfg(unix)]
	let listener = bind_service_local_listener(&socket_name)
		.map_err(|error| format!("Could not create the per-user local service socket: {error}"))?;

	#[cfg(windows)]
	let windows_listener = {
		let runtime = windows_ipc_runtime()?;
		let _guard = runtime.enter();
		bind_windows_tokio_listener(&socket_name)
			.map_err(|error| format!("Could not create the Windows Named Pipe listener: {error}"))?
	};

	let endpoint_path = data_dir.join(ENDPOINT_FILE);
	let endpoint = Endpoint {
		version: SERVICE_PROTOCOL_VERSION,
		name: socket_name,
		address: String::new(),
		token: Uuid::new_v4().to_string(),
	};
	write_private_json(&endpoint_path, &endpoint)
		.map_err(|error| format!("Could not publish service-control endpoint: {error}"))?;

	let state = Arc::new(ServiceState::load(data_dir.join(SUSPENSION_FILE)));
	let running = Arc::new(AtomicBool::new(true));
	let scan_requested = Arc::new(AtomicBool::new(false));
	let remote_check_requested = Arc::new(AtomicBool::new(false));
	let remote_check_running = Arc::new(AtomicBool::new(false));
	let indexing = Arc::new(AtomicBool::new(false));
	let shutdown_requested = Arc::new(AtomicBool::new(false));
	let active_connections = Arc::new(AtomicUsize::new(0));
	let active_requests = Arc::new(AtomicUsize::new(0));
	let thread_state = Arc::clone(&state);
	let thread_running = Arc::clone(&running);
	let thread_scan_requested = Arc::clone(&scan_requested);
	let thread_remote_check_requested = Arc::clone(&remote_check_requested);
	let thread_remote_check_running = Arc::clone(&remote_check_running);
	let thread_indexing = Arc::clone(&indexing);
	let thread_shutdown_requested = Arc::clone(&shutdown_requested);
	let thread_active_connections = Arc::clone(&active_connections);
	let thread_active_requests = Arc::clone(&active_requests);
	let token = endpoint.token.clone();

	#[cfg(windows)]
	let worker = thread::Builder::new()
		.name("gitmanager-server-control".to_string())
		.spawn(move || {
			use interprocess::local_socket::traits::tokio::Listener as _;
			let Ok(runtime) = windows_ipc_runtime() else {
				eprintln!("GitManager service IPC: Windows async runtime unavailable.");
				return;
			};
			runtime.block_on(async move {
				// Overlapped async accept eliminates PIPE_NOWAIT WriteZero bugs
				// and the 100ms polling sleep so concurrent UI calls connect immediately.
				while thread_running.load(Ordering::Relaxed) {
					match tokio::time::timeout(
						Duration::from_millis(150),
						windows_listener.accept(),
					)
					.await
					{
						Ok(Ok(stream)) => {
							if !reserve_service_request_slot(&thread_active_connections) {
								eprintln!(
									"GitManager service IPC: rejected a request because all {} handler slots are occupied.",
									MAX_CONCURRENT_SERVICE_REQUESTS
								);
								drop(stream);
								continue;
							}

							let request_token = token.clone();
							let request_state = Arc::clone(&thread_state);
							let request_scan = Arc::clone(&thread_scan_requested);
							let request_remote_check = Arc::clone(&thread_remote_check_requested);
							let request_remote_running = Arc::clone(&thread_remote_check_running);
							let request_indexing = Arc::clone(&thread_indexing);
							let request_shutdown = Arc::clone(&thread_shutdown_requested);
							let request_running = Arc::clone(&thread_running);
							let connection_counter = Arc::clone(&thread_active_connections);
							let request_counter = Arc::clone(&thread_active_requests);

							tokio::spawn(async move {
								handle_windows_service_connection(
									stream,
									request_token,
									request_state,
									request_scan,
									request_remote_check,
									request_remote_running,
									request_indexing,
									request_shutdown,
									request_running,
									request_counter,
								)
								.await;
								connection_counter.fetch_sub(1, Ordering::Release);
							});
						}
						Ok(Err(error)) => {
							eprintln!("GitManager service IPC: Windows Named Pipe accept error: {error}");
							tokio::time::sleep(Duration::from_millis(50)).await;
						}
						Err(_) => {
							// Periodic wakeup to observe graceful shutdown flag.
						}
					}
				}
			});
		})
		.map_err(|error| format!("Could not start service-control worker: {error}"))?;

	#[cfg(unix)]
	let worker = thread::Builder::new()
		.name("gitmanager-server-control".to_string())
		.spawn(move || {
			while thread_running.load(Ordering::Relaxed) {
				match listener.accept() {
					Ok(stream) => {
						if !reserve_service_request_slot(&thread_active_connections) {
							eprintln!(
								"GitManager service IPC: rejected a request because all {} handler slots are occupied.",
								MAX_CONCURRENT_SERVICE_REQUESTS
							);
							drop(stream);
							continue;
						}

						let request_token = token.clone();
						let request_state = Arc::clone(&thread_state);
						let request_scan = Arc::clone(&thread_scan_requested);
						let request_remote_check = Arc::clone(&thread_remote_check_requested);
						let request_remote_running = Arc::clone(&thread_remote_check_running);
						let request_indexing = Arc::clone(&thread_indexing);
						let request_shutdown = Arc::clone(&thread_shutdown_requested);
						let request_running = Arc::clone(&thread_running);
						let connection_counter = Arc::clone(&thread_active_connections);
						let request_counter = Arc::clone(&thread_active_requests);
						if let Err(error) = thread::Builder::new()
							.name("gitmanager-server-request".to_string())
							.spawn(move || {
								handle_service_connection(
									stream,
									&request_token,
									&request_state,
									&request_scan,
									&request_remote_check,
									&request_remote_running,
									&request_indexing,
									&request_shutdown,
									&request_running,
									Arc::clone(&request_counter),
								);
								connection_counter.fetch_sub(1, Ordering::Release);
							})
						{
							thread_active_connections.fetch_sub(1, Ordering::Release);
							eprintln!("GitManager service could not dispatch a control request: {error}");
						}
					}
					Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
						thread::sleep(Duration::from_millis(20));
					}
					Err(_) => thread::sleep(Duration::from_millis(100)),
				}
			}
		})
		.map_err(|error| format!("Could not start service-control worker: {error}"))?;

    Ok(ServiceControlServer {
        state,
        running,
        worker: Some(worker),
        endpoint_path,
        socket_directory,
        scan_requested,
        remote_check_requested,
        remote_check_running,
        indexing,
        shutdown_requested,
        active_requests,
        _lock_file: lock_file,
    })
}

#[cfg(feature = "account-storage")]
fn load_account_storage(state: &ServiceState) -> ServiceResponse {
    match gitmanager_core::account_store::load_accounts()
        .and_then(|accounts| serde_json::to_value(accounts)
            .map_err(|error| format!("Could not encode saved accounts: {error}")))
    {
        Ok(data) => ServiceResponse {
            ok: true,
            status: state.status("Account metadata loaded from the core service"),
            error: None,
            data: Some(data),
        },
        Err(error) => ServiceResponse {
            ok: false,
            status: state.status("Could not load account metadata"),
            error: Some(error),
            data: None,
        },
    }
}

#[cfg(not(feature = "account-storage"))]
fn load_account_storage(state: &ServiceState) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Account storage is not enabled in this process"),
        error: Some("Account persistence is only available through gitmanager.server.".to_string()),
        data: None,
    }
}

#[cfg(feature = "account-storage")]
fn save_account_storage(state: &ServiceState, payload: serde_json::Value) -> ServiceResponse {
    let result = (|| {
        let metadata_value = payload.get("metadata")
            .cloned()
            .ok_or_else(|| "Account save request is missing metadata.".to_string())?;
        let repositories_value = payload.get("repositories")
            .cloned()
            .ok_or_else(|| "Account save request is missing repository data.".to_string())?;
        let metadata: gitmanager_core::account_store::AccountMetadata =
            serde_json::from_value(metadata_value)
                .map_err(|error| format!("Account metadata payload is invalid: {error}"))?;
        let repositories: Vec<gitmanager_core::models::GitRepositoryInfo> =
            serde_json::from_value(repositories_value)
                .map_err(|error| format!("Account repository cache payload is invalid: {error}"))?;
        gitmanager_core::account_store::save_account(&metadata, &repositories)
    })();

    match result {
        Ok(()) => ServiceResponse {
            ok: true,
            status: state.status("Account metadata saved by the core service"),
            error: None,
            data: None,
        },
        Err(error) => ServiceResponse {
            ok: false,
            status: state.status("Could not save account metadata"),
            error: Some(error),
            data: None,
        },
    }
}

#[cfg(not(feature = "account-storage"))]
fn save_account_storage(state: &ServiceState, _payload: serde_json::Value) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Account storage is not enabled in this process"),
        error: Some("Account persistence is only available through gitmanager.server.".to_string()),
        data: None,
    }
}

#[allow(dead_code)]
fn repository_data_response<T: Serialize>(
    state: &ServiceState,
    description: &str,
    result: Result<T, String>,
) -> ServiceResponse {
    let data = result.and_then(|value| serde_json::to_value(value)
        .map_err(|error| format!("Could not encode {description}: {error}")));
    match data {
        Ok(data) => ServiceResponse {
            ok: true,
            status: state.status(format!("{description} loaded by the core service")),
            error: None,
            data: Some(data),
        },
        Err(error) => ServiceResponse {
            ok: false,
            status: state.status(format!("Could not load {description}")),
            error: Some(error),
            data: None,
        },
    }
}

#[cfg(feature = "repository-data")]
fn load_repository_overview(state: &ServiceState, repo_path: String) -> ServiceResponse {
    let workdir = Path::new(&repo_path);
    let git_dir = workdir.join(".git");
    repository_data_response(
        state,
        "Repository overview",
        gitmanager_core::git_info::extract_git_repository_overview(workdir, &git_dir),
    )
}

#[cfg(feature = "repository-data")]
fn load_commit_history(
    state: &ServiceState,
    repo_path: String,
    offset: usize,
    limit: usize,
    branch_filter: Option<String>,
    search_query: Option<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Commit history page",
        gitmanager_core::git_info::load_repository_commit_history(
            Path::new(&repo_path),
            offset,
            limit,
            branch_filter.as_deref(),
            search_query.as_deref(),
        ),
    )
}

#[cfg(feature = "repository-data")]
fn load_commit_details(
    state: &ServiceState,
    repo_path: String,
    oid: String,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Commit details",
        gitmanager_core::git_info::load_commit_details(Path::new(&repo_path), &oid),
    )
}

#[cfg(feature = "repository-data")]
fn list_repository_files(
    state: &ServiceState,
    repo_path: String,
    relative_path: Option<String>,
    source: String,
    branch: Option<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository directory",
        gitmanager_core::repository_browser::list_repository_files(
            &repo_path,
            relative_path.as_deref(),
            &source,
            branch.as_deref(),
        ),
    )
}

#[cfg(feature = "repository-data")]
fn get_repository_item_properties(state: &ServiceState, repo_path: String, relative_path: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository item properties",
        gitmanager_core::repository_properties::inspect_repository_item(&repo_path, &relative_path),
    )
}

#[cfg(feature = "repository-data")]
fn query_repo(state: &ServiceState, payload: serde_json::Value) -> ServiceResponse {
	let result = serde_json::from_value::<gitmanager_core::repo_ipc::RepoIpcQuery>(payload)
		.map_err(|error| format!("Repository IPC query payload is invalid: {error}"))
		.and_then(|query| gitmanager_core::repo_ipc::execute_repo_ipc_query(&query));
	repository_data_response(state, "Repository IPC query", result)
}

#[cfg(feature = "repository-data")]
fn read_repository_file(
    state: &ServiceState,
    repo_path: String,
    relative_path: String,
    source: String,
    branch: Option<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository file preview",
        gitmanager_core::repository_browser::read_repository_file(
            &repo_path,
            &relative_path,
            &source,
            branch.as_deref(),
        ),
    )
}

#[cfg(feature = "repository-data")]
fn get_repository_index_generation(state: &ServiceState) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository index generation",
        gitmanager_core::repository_index::repository_index_generation()
            .map(|generation| generation.to_string()),
    )
}

#[cfg(feature = "repository-data")]
fn load_indexed_repositories(state: &ServiceState, filter_mode: String) -> ServiceResponse {
    let result = gitmanager_core::repository_index::load_persisted_repository_index()
        .map(|index| {
            let (repositories, truncated) = index
                .map(|index| (index.repositories, index.truncated))
                .unwrap_or_else(|| (Vec::new(), false));
            gitmanager_core::repository_index::build_indexed_summary_with_scan_status(
                repositories,
                &filter_mode,
                truncated,
            )
        });
    repository_data_response(state, "Indexed repository snapshot", result)
}

#[cfg(all(feature = "account-storage", feature = "repository-data", feature = "notification-storage", feature = "preferences-storage", feature = "task-manager"))]
fn load_workspace_snapshot(state: &ServiceState) -> ServiceResponse {
    let result = (|| -> Result<serde_json::Value, String> {
        let index = gitmanager_core::repository_index::load_persisted_repository_index()?;
        let (repositories, truncated) = index
            .map(|index| (index.repositories, index.truncated))
            .unwrap_or_else(|| (Vec::new(), false));
        let repositories =
            gitmanager_core::repository_index::build_indexed_summary_with_scan_status(
                repositories,
                "grouped",
                truncated,
            );
        let tasks = task_manager::get_task_manager_snapshot()?;
        let notifications = gitmanager_core::notification_center::list_notifications()?;
        let preferences = gitmanager_core::load_background_preferences()?;
        let accounts = gitmanager_core::account_store::load_accounts()?;
        let activity_log = gitmanager_core::activity_log::load_recent_activity(120).unwrap_or_default();
        Ok(serde_json::json!({
            "repositories": repositories,
            "tasks": tasks,
            "notifications": notifications,
            "preferences": preferences,
            "accounts": accounts,
            "activity_log": activity_log,
        }))
    })();
    repository_data_response(state, "Workspace snapshot", result)
}

#[cfg(not(feature = "repository-data"))]
fn get_repository_index_generation(state: &ServiceState) -> ServiceResponse {
    service_data_unavailable(state)
}
#[cfg(not(feature = "repository-data"))]
fn load_indexed_repositories(state: &ServiceState, _: String) -> ServiceResponse {
    service_data_unavailable(state)
}

#[cfg(feature = "preferences-storage")]
fn load_app_preferences(state: &ServiceState) -> ServiceResponse {
    repository_data_response(
        state,
        "Application preferences",
        gitmanager_core::load_background_preferences(),
    )
}

#[cfg(feature = "preferences-storage")]
fn save_app_preferences(state: &ServiceState, payload: serde_json::Value) -> ServiceResponse {
    let result = serde_json::from_value::<gitmanager_core::AppPreferences>(payload)
        .map_err(|error| format!("Application preference payload is invalid: {error}"))
        .and_then(|mut preferences| {
            gitmanager_core::app_preferences::save_background_preferences(&mut preferences)?;
            Ok(preferences)
        });
    repository_data_response(state, "Saved application preferences", result)
}

#[cfg(not(feature = "preferences-storage"))]
fn preference_storage_unavailable(state: &ServiceState) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Application preference storage is not enabled in this process"),
        error: Some("Application preference storage is available only through gitmanager.server.".to_string()),
        data: None,
    }
}
#[cfg(not(feature = "preferences-storage"))]
fn load_app_preferences(state: &ServiceState) -> ServiceResponse { preference_storage_unavailable(state) }
#[cfg(not(feature = "preferences-storage"))]
fn save_app_preferences(state: &ServiceState, _: serde_json::Value) -> ServiceResponse { preference_storage_unavailable(state) }

#[cfg(feature = "notification-storage")]
fn list_notifications(state: &ServiceState) -> ServiceResponse {
    repository_data_response(
        state,
        "Notification history",
        gitmanager_core::notification_center::list_notifications(),
    )
}

#[cfg(feature = "notification-storage")]
fn mark_notification_read(state: &ServiceState, id: String) -> ServiceResponse {
    let result = gitmanager_core::notification_center::mark_notification_read(&id)
        .map(|()| serde_json::json!({ "ok": true, "id": id, "read": true }));
    repository_data_response(state, "Notification read update", result)
}

#[cfg(feature = "notification-storage")]
fn dismiss_notification(state: &ServiceState, id: String) -> ServiceResponse {
    let result = gitmanager_core::notification_center::dismiss_notification(&id)
        .map(|()| serde_json::json!({ "ok": true, "id": id, "dismissed": true }));
    repository_data_response(state, "Notification dismissal", result)
}

#[cfg(feature = "notification-storage")]
fn mark_all_notifications_read(state: &ServiceState) -> ServiceResponse {
    repository_data_response(
        state,
        "Bulk notification read update",
        gitmanager_core::notification_center::mark_all_notifications_read(),
    )
}

#[cfg(not(feature = "notification-storage"))]
fn notification_storage_unavailable(state: &ServiceState) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Notification storage is not enabled in this process"),
        error: Some("Notification storage is available only through gitmanager.server.".to_string()),
        data: None,
    }
}
#[cfg(not(feature = "notification-storage"))]
fn list_notifications(state: &ServiceState) -> ServiceResponse { notification_storage_unavailable(state) }
#[cfg(not(feature = "notification-storage"))]
fn mark_notification_read(state: &ServiceState, _: String) -> ServiceResponse { notification_storage_unavailable(state) }
#[cfg(not(feature = "notification-storage"))]
fn dismiss_notification(state: &ServiceState, _: String) -> ServiceResponse { notification_storage_unavailable(state) }
#[cfg(not(feature = "notification-storage"))]
fn mark_all_notifications_read(state: &ServiceState) -> ServiceResponse { notification_storage_unavailable(state) }

#[cfg(feature = "repository-data")]
fn load_repository_preferences(
    state: &ServiceState,
    repo_path: String,
    repo_id: Option<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository preferences",
        gitmanager_core::repository_preferences::load_repository_preferences(
            &repo_path,
            repo_id.as_deref(),
        ),
    )
}

#[cfg(feature = "repository-data")]
fn save_repository_preferences(
    state: &ServiceState,
    repo_path: String,
    payload: serde_json::Value,
) -> ServiceResponse {
    let result = serde_json::from_value::<gitmanager_core::RepositoryPreferences>(payload)
        .map_err(|error| format!("Repository preference payload is invalid: {error}"))
        .and_then(|settings| {
            gitmanager_core::repository_preferences::save_repository_preferences(&repo_path, settings)
        });
    if result.is_ok() {
        let repo_label = std::path::Path::new(&repo_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&repo_path)
            .to_string();
        let _ = gitmanager_core::activity_log::record_activity(
            "settings",
            "completed",
            &repo_label,
            Some(repo_path.clone()),
            format!("Updated settings for {repo_label}"),
            "Saved repository-specific GitManager preferences".to_string(),
            Some(format!("Path: {repo_path}\nFile: .git/info/gitmanager-settings.json")),
            None,
        );
    }
    repository_data_response(state, "Saved repository preferences", result)
}

#[cfg(not(feature = "repository-data"))]
fn load_repository_preferences(
    state: &ServiceState, _: String, _: Option<String>,
) -> ServiceResponse {
    service_workspace_unavailable(state)
}
#[cfg(not(feature = "repository-data"))]
fn save_repository_preferences(
    state: &ServiceState, _: String, _: serde_json::Value,
) -> ServiceResponse {
    service_workspace_unavailable(state)
}

#[cfg(feature = "provider-sync")]
fn detect_github_identity(state: &ServiceState) -> ServiceResponse {
    repository_data_response(
        state,
        "GitHub CLI identity",
        provider_sync::detect_github_identity(),
    )
}

#[cfg(feature = "provider-sync")]
fn connect_git_account(state: &ServiceState, payload: serde_json::Value) -> ServiceResponse {
    let result = serde_json::from_value::<gitmanager_core::account_types::ProviderAccountRequest>(payload)
        .map_err(|error| format!("Provider account request is invalid: {error}"))
        .and_then(|request| {
            let use_github_cli = request.provider.eq_ignore_ascii_case("github")
                && request.username_or_host.trim().is_empty()
                && request.access_token.as_ref()
                    .map(|value| value.trim().is_empty())
                    .unwrap_or(true);
            let summary = if use_github_cli {
                provider_sync::fetch_github_cli_account()?
            } else {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| format!("Could not initialize provider sync runtime: {error}"))?;
                runtime.block_on(provider_sync::fetch_remote_account_repositories(request))?
            };

            let updated_at_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64;
            let metadata = gitmanager_core::account_store::AccountMetadata {
                provider: summary.provider.clone(),
                account_login: summary.account_login.clone(),
                display_name: summary.display_name.clone(),
                email: summary.email.clone(),
                avatar_url: summary.avatar_url.clone(),
                profile_url: summary.profile_url.clone(),
                updated_at_unix_ms,
            };
            // Only non-secret metadata and provider repository data are saved.
            // The request token is dropped with this function and never persisted.
            gitmanager_core::account_store::save_account(&metadata, &summary.repositories)?;
            Ok(summary)
        });
    repository_data_response(state, "Connected provider account", result)
}

#[cfg(not(feature = "provider-sync"))]
fn provider_sync_unavailable(state: &ServiceState) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Provider synchronization is available only in gitmanager.server"),
        error: Some("Account provider synchronization is available only through gitmanager.server.".to_string()),
        data: None,
    }
}
#[cfg(not(feature = "provider-sync"))]
fn detect_github_identity(state: &ServiceState) -> ServiceResponse {
    provider_sync_unavailable(state)
}
#[cfg(not(feature = "provider-sync"))]
fn connect_git_account(state: &ServiceState, _: serde_json::Value) -> ServiceResponse {
    provider_sync_unavailable(state)
}

#[cfg(feature = "archive-operations")]
fn capture_repository_archive(
    state: &ServiceState,
    repo_path: String,
    kind: String,
    archive_root: Option<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository archive capture",
        gitmanager_archive::capture_repository(&repo_path, archive_root.as_deref(), &kind),
    )
}

#[cfg(feature = "archive-operations")]
fn list_repository_archives(
    state: &ServiceState,
    repo_path: String,
    kind: Option<String>,
    archive_root: Option<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository archive list",
        gitmanager_archive::list_repository_archives(
            &repo_path,
            archive_root.as_deref(),
            kind.as_deref(),
        ),
    )
}

#[cfg(feature = "archive-operations")]
fn restore_repository_archive(
    state: &ServiceState,
    repo_path: String,
    destination_path: String,
    snapshot_id: String,
    kind: String,
    archive_root: Option<String>,
    confirm_replace: bool,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository archive restore",
        gitmanager_archive::restore_repository_archive(
            &repo_path,
            &destination_path,
            archive_root.as_deref(),
            &kind,
            &snapshot_id,
            confirm_replace,
        ),
    )
}

#[cfg(feature = "archive-operations")]
fn get_archive_cloud_storage_info(state: &ServiceState, archive_root: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Archive cloud storage information",
        gitmanager_archive::archive_cloud_storage_info(Path::new(&archive_root)),
    )
}

#[cfg(feature = "archive-operations")]
fn configure_archive_cloud_storage(
    state: &ServiceState,
    archive_root: String,
    provider_json: String,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Archive cloud storage configuration",
        gitmanager_archive::configure_archive_cloud_storage(Some(&archive_root), &provider_json),
    )
}

#[cfg(feature = "archive-operations")]
fn disable_archive_cloud_storage(state: &ServiceState, archive_root: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Archive cloud storage configuration",
        gitmanager_archive::disable_archive_cloud_storage(Some(&archive_root)),
    )
}

#[cfg(feature = "archive-operations")]
fn sync_archive_cloud_storage(state: &ServiceState, archive_root: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Archive cloud storage synchronization",
        gitmanager_archive::sync_archive_cloud_storage(Some(&archive_root)),
    )
}

#[cfg(not(feature = "archive-operations"))]
fn archive_service_unavailable(state: &ServiceState) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Archive engine is available only in gitmanager.server"),
        error: Some("Repository archive operations are available only through gitmanager.server.".to_string()),
        data: None,
    }
}
#[cfg(not(feature = "archive-operations"))]
fn capture_repository_archive(
    state: &ServiceState, _: String, _: String, _: Option<String>,
) -> ServiceResponse { archive_service_unavailable(state) }
#[cfg(not(feature = "archive-operations"))]
fn list_repository_archives(
    state: &ServiceState, _: String, _: Option<String>, _: Option<String>,
) -> ServiceResponse { archive_service_unavailable(state) }
#[cfg(not(feature = "archive-operations"))]
fn restore_repository_archive(
    state: &ServiceState, _: String, _: String, _: String, _: String, _: Option<String>, _: bool,
) -> ServiceResponse { archive_service_unavailable(state) }
#[cfg(not(feature = "archive-operations"))]
fn get_archive_cloud_storage_info(state: &ServiceState, _: String) -> ServiceResponse {
    archive_service_unavailable(state)
}
#[cfg(not(feature = "archive-operations"))]
fn configure_archive_cloud_storage(state: &ServiceState, _: String, _: String) -> ServiceResponse {
    archive_service_unavailable(state)
}
#[cfg(not(feature = "archive-operations"))]
fn disable_archive_cloud_storage(state: &ServiceState, _: String) -> ServiceResponse {
    archive_service_unavailable(state)
}
#[cfg(not(feature = "archive-operations"))]
fn sync_archive_cloud_storage(state: &ServiceState, _: String) -> ServiceResponse {
    archive_service_unavailable(state)
}

#[cfg(feature = "repository-data")]
fn save_conflict_resolution(
    state: &ServiceState,
    repo_path: String,
    relative_path: String,
    content: String,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Conflict resolution",
        gitmanager_core::repository_workspace::save_conflict_resolution(
            &repo_path, &relative_path, &content,
        ),
    )
}

#[cfg(feature = "repository-data")]
fn preview_repository_pull(state: &ServiceState, repo_path: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Pull preview",
        gitmanager_core::repository_workspace::preview_repository_pull(&repo_path),
    )
}

#[cfg(feature = "repository-data")]
fn get_repository_changes(state: &ServiceState, repo_path: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository changes",
        gitmanager_core::repository_workspace::get_repository_changes(&repo_path),
    )
}

#[cfg(feature = "repository-data")]
fn read_repository_file_diff(
    state: &ServiceState,
    repo_path: String,
    relative_path: String,
    staged: bool,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository file diff",
        gitmanager_core::repository_workspace::read_repository_file_diff(
            &repo_path, &relative_path, staged,
        ),
    )
}

#[cfg(feature = "repository-data")]
fn fetch_repository_remote(
    state: &ServiceState,
    repo_path: String,
    remote_name: String,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Remote fetch",
        gitmanager_core::repository_workspace::fetch_repository_remote(&repo_path, &remote_name),
    )
}

#[cfg(feature = "repository-data")]
fn stage_repository_paths(
    state: &ServiceState,
    repo_path: String,
    paths: Vec<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Staged repository changes",
        gitmanager_core::repository_workspace::stage_repository_paths(&repo_path, &paths),
    )
}

#[cfg(feature = "repository-data")]
fn unstage_repository_paths(
    state: &ServiceState,
    repo_path: String,
    paths: Vec<String>,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Unstaged repository changes",
        gitmanager_core::repository_workspace::unstage_repository_paths(&repo_path, &paths),
    )
}

#[cfg(feature = "repository-data")]
fn preview_repository_commit(state: &ServiceState, repo_path: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Commit preview",
        gitmanager_core::repository_workspace::preview_repository_commit(&repo_path),
    )
}

#[cfg(feature = "repository-data")]
fn create_repository_commit(
    state: &ServiceState,
    repo_path: String,
    message: String,
    expected_index_tree: String,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Created commit",
        gitmanager_core::repository_workspace::create_repository_commit(
            &repo_path, &message, &expected_index_tree,
        ),
    )
}

#[cfg(feature = "repository-data")]
fn delete_repository_path(
    state: &ServiceState,
    repo_path: String,
    relative_path: String,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Repository deletion",
        gitmanager_core::repository_workspace::delete_repository_path(
            &repo_path, &relative_path,
        ),
    )
}

#[cfg(feature = "repository-data")]
fn prepare_and_pull_repository_update(
    state: &ServiceState,
    repo_path: String,
    expected_branch: String,
    expected_local_oid: String,
    expected_remote_oid: String,
    expected_status_token: String,
    mode: String,
    stage_paths: Vec<String>,
    commit_message: String,
) -> ServiceResponse {
    let repo_label = std::path::Path::new(&repo_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&repo_path)
        .to_string();
    let result = gitmanager_core::repository_workspace::prepare_and_pull_repository_update(
        &repo_path,
        &expected_branch,
        &expected_local_oid,
        &expected_remote_oid,
        &expected_status_token,
        &mode,
        &stage_paths,
        &commit_message,
    );
    match &result {
        Ok(report) => {
            let _ = gitmanager_core::activity_log::record_activity(
                "pull",
                "completed",
                &repo_label,
                Some(repo_path.clone()),
                format!("Pulled {repo_label} ({expected_branch})"),
                format!("Mode: {mode} · {}", report.message),
                Some(format!(
                    "Path: {repo_path}\nBranch: {expected_branch}\nMode: {mode}\nSummary: {}",
                    report.message
                )),
                None,
            );
        }
        Err(error) => {
            let _ = gitmanager_core::activity_log::record_activity(
                "pull",
                "failed",
                &repo_label,
                Some(repo_path.clone()),
                format!("Pull failed for {repo_label}"),
                error.clone(),
                Some(format!("Path: {repo_path}\nBranch: {expected_branch}\nError: {error}")),
                None,
            );
        }
    }
    repository_data_response(state, "Pull execution", result)
}

#[cfg(feature = "repository-data")]
fn list_local_repository_branches(state: &ServiceState, repo_path: String) -> ServiceResponse {
    repository_data_response(
        state,
        "Local branches",
        gitmanager_core::git_info::list_local_repository_branches(Path::new(&repo_path)),
    )
}

#[cfg(feature = "repository-data")]
fn switch_repository_branch(
    state: &ServiceState,
    repo_path: String,
    branch_name: String,
) -> ServiceResponse {
    repository_data_response(
        state,
        "Branch switch",
        gitmanager_core::git_info::switch_repository_branch(
            Path::new(&repo_path), &branch_name,
        ),
    )
}

#[cfg(not(feature = "repository-data"))]
fn service_workspace_unavailable(state: &ServiceState) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Repository workspace IPC is not enabled in this process"),
        error: Some("Repository workspace operations are available only through gitmanager.server.".to_string()),
        data: None,
    }
}

#[cfg(not(feature = "repository-data"))]
fn save_conflict_resolution(state: &ServiceState, _: String, _: String, _: String) -> ServiceResponse {
    service_workspace_unavailable(state)
}
#[cfg(not(feature = "repository-data"))]
fn preview_repository_pull(state: &ServiceState, _: String) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn get_repository_changes(state: &ServiceState, _: String) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn read_repository_file_diff(state: &ServiceState, _: String, _: String, _: bool) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn fetch_repository_remote(state: &ServiceState, _: String, _: String) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn stage_repository_paths(state: &ServiceState, _: String, _: Vec<String>) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn unstage_repository_paths(state: &ServiceState, _: String, _: Vec<String>) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn preview_repository_commit(state: &ServiceState, _: String) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn create_repository_commit(state: &ServiceState, _: String, _: String, _: String) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn delete_repository_path(state: &ServiceState, _: String, _: String) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn prepare_and_pull_repository_update(
    state: &ServiceState, _: String, _: String, _: String, _: String, _: String, _: String, _: Vec<String>, _: String,
) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn list_local_repository_branches(state: &ServiceState, _: String) -> ServiceResponse { service_workspace_unavailable(state) }
#[cfg(not(feature = "repository-data"))]
fn switch_repository_branch(state: &ServiceState, _: String, _: String) -> ServiceResponse { service_workspace_unavailable(state) }

#[cfg(not(feature = "repository-data"))]
fn list_repository_files(
    state: &ServiceState,
    _repo_path: String,
    _relative_path: Option<String>,
    _source: String,
    _branch: Option<String>,
) -> ServiceResponse {
    service_data_unavailable(state)
}

#[cfg(not(feature = "repository-data"))]
fn get_repository_item_properties(state: &ServiceState, _: String, _: String) -> ServiceResponse {
    service_data_unavailable(state)
}

#[cfg(not(feature = "repository-data"))]
fn query_repo(state: &ServiceState, _payload: serde_json::Value) -> ServiceResponse {
	service_data_unavailable(state)
}

#[cfg(not(feature = "repository-data"))]
fn read_repository_file(
    state: &ServiceState,
    _repo_path: String,
    _relative_path: String,
    _source: String,
    _branch: Option<String>,
) -> ServiceResponse {
    service_data_unavailable(state)
}

#[cfg(not(feature = "repository-data"))]
fn load_repository_overview(state: &ServiceState, _repo_path: String) -> ServiceResponse {
    service_data_unavailable(state)
}

#[cfg(not(feature = "repository-data"))]
fn load_commit_history(
    state: &ServiceState,
    _repo_path: String,
    _offset: usize,
    _limit: usize,
    _branch_filter: Option<String>,
    _search_query: Option<String>,
) -> ServiceResponse {
    service_data_unavailable(state)
}

#[cfg(not(feature = "repository-data"))]
fn load_commit_details(
    state: &ServiceState,
    _repo_path: String,
    _oid: String,
) -> ServiceResponse {
    service_data_unavailable(state)
}

#[cfg(not(feature = "repository-data"))]
fn service_data_unavailable(state: &ServiceState) -> ServiceResponse {
    ServiceResponse {
        ok: false,
        status: state.status("Repository data IPC is not enabled in this process"),
        error: Some("Repository data is available only through gitmanager.server.".to_string()),
        data: None,
    }
}

fn repository_operation_lock(repo_path: &str) -> Arc<RwLock<()>> {
    static REPOSITORY_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> = OnceLock::new();
    let key = fs::canonicalize(repo_path).unwrap_or_else(|_| PathBuf::from(repo_path));
    let locks = REPOSITORY_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locks = locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // Drop idle lock entries so visiting repositories over time cannot grow
    // this registry without bound. Active readers/writers keep a strong ref.
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    Arc::clone(locks.entry(key).or_insert_with(|| Arc::new(RwLock::new(()))))
}

/// Runs a read-only operation. Other reads for this repository remain concurrent,
/// while a writer waits until all readers have finished.
pub fn with_repository_read_lock<T>(
    repo_path: &str,
    operation: impl FnOnce() -> T,
) -> T {
    let lock = repository_operation_lock(repo_path);
    let _guard = lock.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    operation()
}

/// Runs a repository mutation exclusively against all reads and other writes.
pub fn with_repository_operation_lock<T>(
    repo_path: &str,
    operation: impl FnOnce() -> T,
) -> T {
    let lock = repository_operation_lock(repo_path);
    let _guard = lock.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    operation()
}

/// Serializes archive work for one repository while allowing normal read-only
/// views to proceed. The shared reader lock still excludes Git writes until the
/// archive operation has captured a consistent worktree/ref state.
pub fn with_repository_archive_lock<T>(
    repo_path: &str,
    operation: impl FnOnce() -> T,
) -> T {
    static ARCHIVE_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let key = fs::canonicalize(repo_path).unwrap_or_else(|_| PathBuf::from(repo_path));
    let lock = {
        let locks = ARCHIVE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut locks = locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        Arc::clone(locks.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
    };
    let repository_lock = repository_operation_lock(repo_path);
    let _read_guard = repository_lock.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _archive_guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    operation()
}

#[cfg(feature = "task-manager")]
fn task_manager_response<T: Serialize>(
    state: &ServiceState,
    result: Result<T, String>,
    label: &str,
) -> ServiceResponse {
    match result {
        Ok(value) => match serde_json::to_value(value) {
            Ok(data) => ServiceResponse { ok: true, status: state.status(label), error: None, data: Some(data) },
            Err(error) => ServiceResponse { ok: false, status: state.status("TaskManager response serialization failed"), error: Some(format!("Could not encode TaskManager response: {error}")), data: None },
        },
        Err(error) => ServiceResponse { ok: false, status: state.status(label), error: Some(error), data: None },
    }
}

/// Executes an authenticated IPC request frame and returns `(response_bytes, shutdown_after_response)`.
/// Shared by both the Windows Tokio overlapped pipe handler and the Unix socket handler.
fn dispatch_service_request_frame(
	request_frame: io::Result<Vec<u8>>,
	token: &str,
	state: &ServiceState,
	scan_requested: &AtomicBool,
	remote_check_requested: &AtomicBool,
	remote_check_running: &AtomicBool,
	indexing: &AtomicBool,
) -> (Option<Vec<u8>>, bool) {
	let mut shutdown_after_response = false;
	if let Err(error) = &request_frame {
		eprintln!(
			"GitManager service IPC: rejected an incomplete/invalid client request: {error}"
		);
	}
	let response = match request_frame {
        Err(error) => ServiceResponse {
            ok: false,
            status: state.status("Invalid service-control request"),
            error: Some(format!("Invalid or oversized request: {error}")),
            data: None,
        },
        Ok(bytes) => match serde_json::from_slice::<ServiceRequest>(&bytes) {
            Ok(request) if request.token == token => match request.command {
                ServiceCommand::Shutdown => {
                    shutdown_after_response = true;
                    ServiceResponse {
                        ok: true,
                        status: state.status("Graceful service shutdown acknowledged"),
                        error: None,
                        data: None,
                    }
                },
                ServiceCommand::Status => {
                    let mut status = state.status("Background service status");
                    status.remote_check_pending = remote_check_requested.load(Ordering::Acquire);
                    status.remote_check_running = remote_check_running.load(Ordering::Acquire);
                    status.indexing = indexing.load(Ordering::Acquire);
                    ServiceResponse {
                        ok: true,
                        status,
                        error: None,
                        data: None,
                    }
                },
                ServiceCommand::Suspend { seconds } => ServiceResponse {
                    ok: true,
                    status: state.suspend(seconds),
                    error: None,
                    data: None,
                },
                ServiceCommand::Resume => ServiceResponse {
                    ok: true,
                    status: state.resume(),
                    error: None,
                    data: None,
                },
                ServiceCommand::RequestScan => {
                    scan_requested.store(true, Ordering::Release);
                    ServiceResponse {
                        ok: true,
                        status: state.status("Repository index refresh queued"),
                        error: None,
                        data: None,
                    }
                },
                ServiceCommand::RequestRemoteCheck => {
                    remote_check_requested.store(true, Ordering::Release);
                    let mut status = state.status("Remote repository check queued");
                    status.remote_check_pending = true;
                    status.remote_check_running = remote_check_running.load(Ordering::Acquire);
                    status.indexing = indexing.load(Ordering::Acquire);
                    ServiceResponse {
                        ok: true,
                        status,
                        error: None,
                        data: None,
                    }
                },
                ServiceCommand::LoadAccounts => load_account_storage(state),
                ServiceCommand::SaveAccount { payload } => save_account_storage(state, payload),
                ServiceCommand::InspectRepository { repo_path } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || load_repository_overview(state, repo_path))
                }
                ServiceCommand::Repo { query } => {
                    let lock_path = query
                        .get("repoPath")
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string);
                    if let Some(path) = lock_path {
                        with_repository_read_lock(&path, || query_repo(state, query))
                    } else {
                        query_repo(state, query)
                    }
                }
                ServiceCommand::LoadCommitHistory {
                    repo_path, offset, limit, branch_filter, search_query,
                } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || load_commit_history(
                        state, repo_path, offset, limit, branch_filter, search_query,
                    ))
                }
                ServiceCommand::GetCommitDetails { repo_path, oid } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || load_commit_details(state, repo_path, oid))
                }
                ServiceCommand::ListRepositoryFiles {
                    repo_path, relative_path, source, branch,
                } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || list_repository_files(
                        state, repo_path, relative_path, source, branch,
                    ))
                }
                ServiceCommand::GetRepositoryItemProperties { repo_path, relative_path } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || get_repository_item_properties(state, repo_path, relative_path))
                }
                ServiceCommand::ReadRepositoryFile {
                    repo_path, relative_path, source, branch,
                } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || read_repository_file(
                        state, repo_path, relative_path, source, branch,
                    ))
                }
                ServiceCommand::SaveConflictResolution { repo_path, relative_path, content } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        save_conflict_resolution(state, repo_path, relative_path, content)
                    })
                }
                ServiceCommand::PreviewRepositoryPull { repo_path } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || preview_repository_pull(state, repo_path))
                }
                ServiceCommand::GetRepositoryChanges { repo_path } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || get_repository_changes(state, repo_path))
                }
                ServiceCommand::ReadRepositoryFileDiff { repo_path, relative_path, staged } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || {
                        read_repository_file_diff(state, repo_path, relative_path, staged)
                    })
                }
                ServiceCommand::FetchRepositoryRemote { repo_path, remote_name } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        fetch_repository_remote(state, repo_path, remote_name)
                    })
                }
                ServiceCommand::StageRepositoryPaths { repo_path, paths } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || stage_repository_paths(state, repo_path, paths))
                }
                ServiceCommand::UnstageRepositoryPaths { repo_path, paths } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || unstage_repository_paths(state, repo_path, paths))
                }
                ServiceCommand::PreviewRepositoryCommit { repo_path } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || preview_repository_commit(state, repo_path))
                }
                ServiceCommand::CreateRepositoryCommit { repo_path, message, expected_index_tree } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        create_repository_commit(state, repo_path, message, expected_index_tree)
                    })
                }
                ServiceCommand::DeleteRepositoryPath { repo_path, relative_path } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        delete_repository_path(state, repo_path, relative_path)
                    })
                }
                ServiceCommand::PrepareAndPullRepositoryUpdate {
                    repo_path, expected_branch, expected_local_oid, expected_remote_oid,
                    expected_status_token, mode, stage_paths, commit_message,
                } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || prepare_and_pull_repository_update(
                        state, repo_path, expected_branch, expected_local_oid, expected_remote_oid,
                        expected_status_token, mode, stage_paths, commit_message,
                    ))
                }
                ServiceCommand::ListLocalRepositoryBranches { repo_path } => {
                    let lock_path = repo_path.clone();
                    with_repository_read_lock(&lock_path, || list_local_repository_branches(state, repo_path))
                }
                ServiceCommand::SwitchRepositoryBranch { repo_path, branch_name } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        switch_repository_branch(state, repo_path, branch_name)
                    })
                }
                ServiceCommand::ListNotifications => list_notifications(state),
                ServiceCommand::MarkNotificationRead { id } => mark_notification_read(state, id),
                ServiceCommand::DismissNotification { id } => dismiss_notification(state, id),
                ServiceCommand::MarkAllNotificationsRead => mark_all_notifications_read(state),
                ServiceCommand::LoadAppPreferences => load_app_preferences(state),
                ServiceCommand::SaveAppPreferences { payload } => save_app_preferences(state, payload),
                ServiceCommand::GetRepositoryIndexGeneration => get_repository_index_generation(state),
                ServiceCommand::LoadIndexedRepositories { filter_mode } =>
                    load_indexed_repositories(state, filter_mode),
                #[cfg(all(feature = "account-storage", feature = "repository-data", feature = "notification-storage", feature = "preferences-storage", feature = "task-manager"))]
                ServiceCommand::LoadWorkspaceSnapshot => load_workspace_snapshot(state),
                ServiceCommand::LoadRepositoryPreferences { repo_path, repo_id } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        load_repository_preferences(state, repo_path, repo_id)
                    })
                }
                ServiceCommand::SaveRepositoryPreferences { repo_path, payload } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        save_repository_preferences(state, repo_path, payload)
                    })
                }
                ServiceCommand::CaptureRepositoryArchive { repo_path, kind, archive_root } => {
                    let lock_path = repo_path.clone();
                    with_repository_archive_lock(&lock_path, || {
                        capture_repository_archive(state, repo_path, kind, archive_root)
                    })
                }
                ServiceCommand::ListRepositoryArchives { repo_path, kind, archive_root } => {
                    let lock_path = repo_path.clone();
                    with_repository_archive_lock(&lock_path, || {
                        list_repository_archives(state, repo_path, kind, archive_root)
                    })
                }
                ServiceCommand::RestoreRepositoryArchive {
                    repo_path, destination_path, snapshot_id, kind, archive_root, confirm_replace,
                } => {
                    let lock_path = repo_path.clone();
                    with_repository_operation_lock(&lock_path, || {
                        restore_repository_archive(
                            state, repo_path, destination_path, snapshot_id, kind, archive_root, confirm_replace,
                        )
                    })
                }
                ServiceCommand::GetArchiveCloudStorageInfo { archive_root } =>
                    get_archive_cloud_storage_info(state, archive_root),
                ServiceCommand::ConfigureArchiveCloudStorage { archive_root, provider_json } =>
                    configure_archive_cloud_storage(state, archive_root, provider_json),
                ServiceCommand::DisableArchiveCloudStorage { archive_root } =>
                    disable_archive_cloud_storage(state, archive_root),
                ServiceCommand::SyncArchiveCloudStorage { archive_root } =>
                    sync_archive_cloud_storage(state, archive_root),
                ServiceCommand::DetectGitHubIdentity => detect_github_identity(state),
                ServiceCommand::ConnectGitAccount { payload } => connect_git_account(state, payload),
                #[cfg(feature = "task-manager")]
                ServiceCommand::GetTaskManagerSnapshot =>
                    task_manager_response(state, task_manager::get_task_manager_snapshot(), "TaskManager snapshot loaded"),
                #[cfg(feature = "task-manager")]
                ServiceCommand::EnqueueRepoTask { payload } => {
                    let request = serde_json::from_value(payload)
                        .map_err(|error| format!("Invalid TaskManager enqueue request: {error}"));
                    task_manager_response(state, request.and_then(task_manager::enqueue_repo_task), "Task queued")
                }
                #[cfg(feature = "task-manager")]
                ServiceCommand::CancelRepoTask { task_id } =>
                    task_manager_response(state, task_manager::cancel_repo_task(task_id), "Task cancellation processed"),
                #[cfg(feature = "task-manager")]
                ServiceCommand::ReorderRepoTask { repo_key, task_id } =>
                    task_manager_response(state, task_manager::reorder_repo_task(repo_key, task_id), "Task queue reordered"),
                #[cfg(feature = "task-manager")]
                ServiceCommand::SetTaskQueuePaused { paused } =>
                    task_manager_response(state, task_manager::set_task_queue_paused(paused), "Task queue state updated"),
                #[cfg(feature = "task-manager")]
                ServiceCommand::RevertHistoryTask { task_id } =>
                    task_manager_response(state, task_manager::revert_history_task(task_id), "Task history reverted"),
                #[cfg(feature = "task-manager")]
                ServiceCommand::RedoHistoryTask { task_id } =>
                    task_manager_response(state, task_manager::redo_history_task(task_id), "Task history restored"),
            },
            Ok(_) => ServiceResponse {
                ok: false,
                status: state.status("Unauthorized service-control request"),
                error: Some("Authentication failed".to_string()),
                data: None,
            },
            Err(error) => ServiceResponse {
                ok: false,
                status: state.status("Invalid service-control request"),
                error: Some(format!("Invalid request: {error}")),
                data: None,
            },
        }
    };

	let encoded = match serde_json::to_vec(&response) {
		Ok(bytes) if (bytes.len() as u64) < MAX_MESSAGE_BYTES => Some(bytes),
		Ok(_) => serde_json::to_vec(&ServiceResponse {
			ok: false,
			status: state.status("Service response exceeded its size limit"),
			error: Some("The service response is too large to send over local IPC.".to_string()),
			data: None,
		})
		.ok(),
		Err(_) => None,
	};
	(encoded, shutdown_after_response)
}

/// Handles a single Windows overlapped Named Pipe connection using Tokio async I/O.
/// Dispatches blocking Git/archive/index commands on `spawn_blocking` so long
/// operations never stall concurrent UI status or read requests.
#[cfg(windows)]
async fn handle_windows_service_connection(
    mut stream: interprocess::local_socket::tokio::Stream,
    token: String,
    state: Arc<ServiceState>,
    scan_requested: Arc<AtomicBool>,
    remote_check_requested: Arc<AtomicBool>,
    remote_check_running: Arc<AtomicBool>,
    indexing: Arc<AtomicBool>,
    shutdown_requested: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    active_requests: Arc<AtomicUsize>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    while running.load(Ordering::Acquire) {
        let request_frame = async {
            let mut header = [0u8; 4];
            stream.read_exact(&mut header).await?;
            let length = u32::from_be_bytes(header) as u64;
            if length == 0 || length >= MAX_MESSAGE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Service IPC frame has an invalid length",
                ));
            }
            let mut payload = vec![0u8; length as usize];
            stream.read_exact(&mut payload).await?;
            Ok::<Vec<u8>, io::Error>(payload)
        }.await;
        if request_frame.is_err() {
            break;
        }
        let _active_request = ActiveServiceRequest::begin(&active_requests);

        let request_token = token.clone();
        let request_state = Arc::clone(&state);
        let request_scan = Arc::clone(&scan_requested);
        let request_remote_check = Arc::clone(&remote_check_requested);
        let request_remote_running = Arc::clone(&remote_check_running);
        let request_indexing = Arc::clone(&indexing);
        let dispatch_result = tokio::task::spawn_blocking(move || {
            dispatch_service_session_frame(
                request_frame,
                &request_token,
                &request_state,
                &request_scan,
                &request_remote_check,
                &request_remote_running,
                &request_indexing,
            )
        }).await;

        let (maybe_bytes, shutdown_after_response) = match dispatch_result {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("GitManager service IPC: request worker panicked: {error}");
                break;
            }
        };
        let Some(response_bytes) = maybe_bytes else {
            break;
        };
        if response_bytes.is_empty() || response_bytes.len() as u64 >= MAX_MESSAGE_BYTES {
            break;
        }
        let Ok(length) = u32::try_from(response_bytes.len()) else {
            break;
        };
        let mut frame = Vec::with_capacity(response_bytes.len() + 4);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(&response_bytes);

        let write_result = tokio::time::timeout(Duration::from_secs(15), async {
            stream.write_all(&frame).await?;
            stream.flush().await
        }).await;
        let response_sent = matches!(write_result, Ok(Ok(())));
        if !response_sent {
            match write_result {
                Ok(Err(error)) => eprintln!("GitManager service IPC: could not send session response: {error}"),
                Err(_) => eprintln!("GitManager service IPC: timed out sending session response."),
                _ => {}
            }
            break;
        }
        if shutdown_after_response {
            shutdown_requested.store(true, Ordering::Release);
            running.store(false, Ordering::Release);
            break;
        }
    }
}

#[cfg(unix)]
fn handle_service_connection(
    mut stream: LocalSocketStream,
    token: &str,
    state: &ServiceState,
    scan_requested: &AtomicBool,
    remote_check_requested: &AtomicBool,
    remote_check_running: &AtomicBool,
    indexing: &AtomicBool,
    shutdown_requested: &AtomicBool,
    running: &AtomicBool,
    active_requests: Arc<AtomicUsize>,
) {
    // A connected UI keeps this stream open for its lifetime. EOF or an invalid
    // frame closes only this session; the listener and other clients continue.
    let _ = stream.set_send_timeout(Some(Duration::from_secs(15)));

    while running.load(Ordering::Acquire) {
        let request_frame = read_service_frame(&mut stream);
        if request_frame.is_err() {
            break;
        }
        let _active_request = ActiveServiceRequest::begin(&active_requests);
        let (maybe_bytes, shutdown_after_response) = dispatch_service_session_frame(
            request_frame,
            token,
            state,
            scan_requested,
            remote_check_requested,
            remote_check_running,
            indexing,
        );
        let Some(response_bytes) = maybe_bytes else {
            break;
        };
        if let Err(error) = write_service_frame(&mut stream, &response_bytes) {
            eprintln!(
                "GitManager service IPC: could not send {}-byte session response: {error}",
                response_bytes.len()
            );
            break;
        }
        if shutdown_after_response {
            shutdown_requested.store(true, Ordering::Release);
            running.store(false, Ordering::Release);
            break;
        }
    }
}


fn dispatch_service_session_frame(
    request_frame: io::Result<Vec<u8>>,
    token: &str,
    state: &ServiceState,
    scan_requested: &AtomicBool,
    remote_check_requested: &AtomicBool,
    remote_check_running: &AtomicBool,
    indexing: &AtomicBool,
) -> (Option<Vec<u8>>, bool) {
    let Ok(bytes) = request_frame else {
        return (None, false);
    };
    let Ok(session_request) = serde_json::from_slice::<ServiceSessionRequest>(&bytes) else {
        eprintln!("GitManager service IPC: rejected an invalid persistent-session envelope.");
        return (None, false);
    };
    let request_id = session_request.request_id;
    let request_bytes = match serde_json::to_vec(&session_request.request) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("GitManager service IPC: could not decode session request: {error}");
            return (None, false);
        }
    };
    let (response_bytes, shutdown_after_response) = dispatch_service_request_frame(
        Ok(request_bytes),
        token,
        state,
        scan_requested,
        remote_check_requested,
        remote_check_running,
        indexing,
    );
    let Some(response_bytes) = response_bytes else {
        return (None, shutdown_after_response);
    };
    let response = match serde_json::from_slice::<ServiceResponse>(&response_bytes) {
        Ok(response) => response,
        Err(error) => {
            eprintln!("GitManager service IPC: service produced an invalid response: {error}");
            return (None, shutdown_after_response);
        }
    };
    let envelope = ServiceSessionResponse { request_id, response };
    match serde_json::to_vec(&envelope) {
        Ok(bytes) => (Some(bytes), shutdown_after_response),
        Err(error) => {
            eprintln!("GitManager service IPC: could not encode persistent-session response: {error}");
            (None, shutdown_after_response)
        }
    }
}

fn is_legacy_protocol_command_compatible(command: &ServiceCommand) -> bool {
    matches!(command, ServiceCommand::Status)
}

fn finish_service_response(
    endpoint_version: u32,
    response_bytes: &[u8],
) -> Result<ServiceResponse, String> {
    let mut response: ServiceResponse = serde_json::from_slice(response_bytes)
        .map_err(|error| format!("Service-control response was invalid: {error}"))?;
    if response.status.protocol_version == 0 {
        response.status.protocol_version = endpoint_version;
    }
    if !response.ok {
        return Err(response.error.unwrap_or_else(|| "Service-control request was rejected.".to_string()));
    }
    Ok(response)
}

/// Protocol v1-v3 used loopback TCP and an unframed JSON stream.
/// Only Status is allowed here so the UI can identify and replace an older worker.
fn send_legacy_tcp_status(endpoint: &Endpoint) -> Result<ServiceResponse, String> {
    if endpoint.address.trim().is_empty() {
        return Err("The previous GitManager service did not publish a TCP endpoint.".to_string());
    }
    let address: SocketAddr = endpoint.address.parse()
        .map_err(|_| "Legacy service-control address is invalid.".to_string())?;
    if !address.ip().is_loopback() {
        return Err("Legacy service-control endpoint is not a loopback address.".to_string());
    }
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| format!("Could not connect to the previous GitManager service: {error}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(3))).ok();

    let request = ServiceRequest {
        token: endpoint.token.clone(),
        command: ServiceCommand::Status,
    };
    let encoded = serde_json::to_vec(&request)
        .map_err(|error| format!("Could not encode legacy status request: {error}"))?;
    stream.write_all(&encoded)
        .map_err(|error| format!("Could not send legacy service status request: {error}"))?;
    stream.shutdown(std::net::Shutdown::Write).ok();

    let mut response_bytes = Vec::new();
    stream.take(MAX_MESSAGE_BYTES).read_to_end(&mut response_bytes)
        .map_err(|error| format!("Could not read legacy service status response: {error}"))?;
    if response_bytes.is_empty() || response_bytes.len() as u64 >= MAX_MESSAGE_BYTES {
        return Err("Legacy service status response was empty or exceeded its size limit.".to_string());
    }
    finish_service_response(endpoint.version, &response_bytes)
}

fn send_legacy_local_status(endpoint: &Endpoint) -> Result<ServiceResponse, String> {
    let expected_name = service_socket_name(&gitmanager_data_dir()?).0;
    if endpoint.name != expected_name {
        return Err("Legacy service-control socket name does not match this user's GitManager data directory.".to_string());
    }
    let request = ServiceRequest {
        token: endpoint.token.clone(),
        command: ServiceCommand::Status,
    };
    let encoded = serde_json::to_vec(&request)
        .map_err(|error| format!("Could not encode legacy service status request: {error}"))?;

    #[cfg(unix)]
    let response_bytes = {
        let mut stream = connect_service_local_socket(&endpoint.name, Duration::from_secs(2))
            .map_err(|error| format!("Could not connect to the previous GitManager service: {error}"))?;
        stream.set_recv_timeout(Some(Duration::from_secs(3))).ok();
        stream.set_send_timeout(Some(Duration::from_secs(3))).ok();
        write_service_frame(&mut stream, &encoded)
            .map_err(|error| format!("Could not send legacy service status request: {error}"))?;
        read_service_frame(&mut stream)
            .map_err(|error| format!("Could not read legacy service status response: {error}"))?
    };

    #[cfg(windows)]
    let (response_bytes, pipe_server_pid) = send_windows_service_frame(
        &endpoint.name,
        &encoded,
        Duration::from_secs(2),
        Duration::from_secs(3),
        true,
    )?;

    let response = finish_service_response(endpoint.version, &response_bytes)?;
    #[cfg(windows)]
    if !service_pipe_server_identity_matches(pipe_server_pid, response.status.process_id) {
        return Err(format!(
            "Legacy service IPC peer identity mismatch: pipe PID {pipe_server_pid}, status PID {}.",
            response.status.process_id
        ));
    }
    Ok(response)
}

#[cfg(unix)]
fn send_persistent_service_request(
    endpoint: &Endpoint,
    command: ServiceCommand,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<ServiceResponse, String> {
    let clients = UNIX_SERVICE_CLIENT.get_or_init(|| Mutex::new(None));
    let mut guard = clients.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let replace = guard.as_ref().is_none_or(|client| {
        client.endpoint_name != endpoint.name || client.token != endpoint.token
    });
    if replace {
        *guard = None;
        let stream = connect_service_local_socket(&endpoint.name, connect_timeout)
            .map_err(|error| format!("Could not connect to GitManager core service: {error}"))?;
        guard.replace(UnixServiceClient {
            endpoint_name: endpoint.name.clone(),
            token: endpoint.token.clone(),
            next_request_id: 1,
            stream,
        });
    }

    let result = (|| {
        let client = guard.as_mut().expect("persistent service client was initialized");
        client.stream.set_recv_timeout(Some(read_timeout))
            .map_err(|error| format!("Could not set service IPC receive timeout: {error}"))?;
        client.stream.set_send_timeout(Some(Duration::from_secs(15)))
            .map_err(|error| format!("Could not set service IPC send timeout: {error}"))?;

        let request_id = client.next_request_id;
        client.next_request_id = client.next_request_id.wrapping_add(1).max(1);
        let session_request = ServiceSessionRequest {
            request_id,
            request: ServiceRequest { token: endpoint.token.clone(), command },
        };
        let encoded = serde_json::to_vec(&session_request)
            .map_err(|error| format!("Could not encode persistent service request: {error}"))?;
        if encoded.is_empty() || encoded.len() as u64 >= MAX_MESSAGE_BYTES {
            return Err("Service-control request exceeded its size limit.".to_string());
        }
        write_service_frame(&mut client.stream, &encoded)
            .map_err(|error| format!("Could not send service-control request: {error}"))?;
        let response_bytes = read_service_frame(&mut client.stream)
            .map_err(|error| format!("Could not read service-control response: {error}"))?;
        let envelope: ServiceSessionResponse = serde_json::from_slice(&response_bytes)
            .map_err(|error| format!("Persistent service response was invalid: {error}"))?;
        if envelope.request_id != request_id {
            return Err(format!(
                "Service IPC response ID mismatch: expected {request_id}, received {}.",
                envelope.request_id
            ));
        }
        let response_bytes = serde_json::to_vec(&envelope.response)
            .map_err(|error| format!("Could not decode persistent service response: {error}"))?;
        finish_service_response(endpoint.version, &response_bytes)
    })();

    if result.is_err() {
        // Do not replay a command whose response was lost: a write may already
        // have completed. The next independent request will establish a fresh
        // connection using the current endpoint token.
        *guard = None;
    }
    result
}

#[cfg(windows)]
fn send_persistent_service_request(
    endpoint: &Endpoint,
    command: ServiceCommand,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<ServiceResponse, String> {
    use interprocess::os::windows::named_pipe::pipe_mode;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;

    let runtime = windows_ipc_runtime()?;
    let clients = WINDOWS_SERVICE_CLIENT.get_or_init(|| tokio::sync::Mutex::new(None));
    let endpoint_name = endpoint.name.clone();
    let endpoint_token = endpoint.token.clone();
    let endpoint_version = endpoint.version;
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);

    runtime.spawn(async move {
        let result = async {
            let mut guard = clients.lock().await;
            let replace = guard.as_ref().is_none_or(|client| {
                client.endpoint_name != endpoint_name || client.token != endpoint_token
            });
            if replace {
                *guard = None;
                let pipe = timeout(
                    connect_timeout,
                    interprocess::os::windows::named_pipe::tokio::DuplexPipeStream::<pipe_mode::Bytes>::connect_by_path_with_wait_mode(
                        endpoint_name.as_str(),
                        ConnectWaitMode::Timeout(connect_timeout),
                    ),
                )
                .await
                .map_err(|_| "Timed out connecting to the GitManager service pipe".to_string())?
                .map_err(|error| format!("Could not connect to GitManager service pipe: {error}"))?;
                let server_pid = pipe.server_process_id()
                    .map_err(|error| format!("Could not identify the GitManager pipe server PID: {error}"))?;
                LAST_SERVICE_CONTROL_PEER_PID.store(server_pid, Ordering::Release);
                *guard = Some(WindowsServiceClient {
                    endpoint_name: endpoint_name.clone(),
                    token: endpoint_token.clone(),
                    next_request_id: 1,
                    server_pid,
                    pipe,
                });
            }

            let result = async {
                let client = guard.as_mut().expect("persistent Windows service client was initialized");
                let request_id = client.next_request_id;
                client.next_request_id = client.next_request_id.wrapping_add(1).max(1);
                let session_request = ServiceSessionRequest {
                    request_id,
                    request: ServiceRequest { token: endpoint_token.clone(), command },
                };
                let encoded = serde_json::to_vec(&session_request)
                    .map_err(|error| format!("Could not encode persistent service request: {error}"))?;
                if encoded.is_empty() || encoded.len() as u64 >= MAX_MESSAGE_BYTES {
                    return Err("Service-control request exceeded its size limit.".to_string());
                }
                let length = u32::try_from(encoded.len())
                    .map_err(|_| "Service-control request is too large.".to_string())?;
                let mut frame = Vec::with_capacity(encoded.len() + 4);
                frame.extend_from_slice(&length.to_be_bytes());
                frame.extend_from_slice(&encoded);

                timeout(Duration::from_secs(15), async {
                    client.pipe.write_all(&frame).await?;
                    client.pipe.flush().await
                })
                .await
                .map_err(|_| "Timed out sending the GitManager service request".to_string())?
                .map_err(|error| format!("Could not send GitManager service request: {error}"))?;

                let response_bytes = timeout(read_timeout, async {
                    let mut header = [0u8; 4];
                    client.pipe.read_exact(&mut header).await?;
                    let response_length = u32::from_be_bytes(header) as u64;
                    if response_length == 0 || response_length >= MAX_MESSAGE_BYTES {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "Service IPC response frame has an invalid length"));
                    }
                    let mut response = vec![0u8; response_length as usize];
                    client.pipe.read_exact(&mut response).await?;
                    Ok::<Vec<u8>, io::Error>(response)
                })
                .await
                .map_err(|_| format!("Timed out waiting {} seconds for the GitManager service response", read_timeout.as_secs()))?
                .map_err(|error| format!("Could not read GitManager service response: {error}"))?;

                let envelope: ServiceSessionResponse = serde_json::from_slice(&response_bytes)
                    .map_err(|error| format!("Persistent service response was invalid: {error}"))?;
                if envelope.request_id != request_id {
                    return Err(format!(
                        "Service IPC response ID mismatch: expected {request_id}, received {}.",
                        envelope.request_id
                    ));
                }
                let response_bytes = serde_json::to_vec(&envelope.response)
                    .map_err(|error| format!("Could not decode persistent service response: {error}"))?;
                let response = finish_service_response(endpoint_version, &response_bytes)?;
                if !service_pipe_server_identity_matches(client.server_pid, response.status.process_id) {
                    return Err(format!(
                        "GitManager IPC peer identity mismatch: Windows named pipe is served by PID {}, but the authenticated status frame reported PID {}.",
                        client.server_pid, response.status.process_id
                    ));
                }
                Ok(response)
            }.await;

            if result.is_err() {
                *guard = None;
            }
            result
        }.await;
        let _ = sender.send(result);
    });

    let maximum_wait = connect_timeout + Duration::from_secs(17) + read_timeout;
    receiver.recv_timeout(maximum_wait)
        .map_err(|error| format!("Windows IPC worker did not complete: {error:?}"))?
}

fn send_service_request(command: ServiceCommand) -> Result<ServiceResponse, String> {
    let data_dir = gitmanager_data_dir()?;
    let endpoint_path = data_dir.join(ENDPOINT_FILE);
    let content = fs::read(&endpoint_path)
        .map_err(|error| format!("GitManager core service is not reachable: {error}"))?;
    if content.len() > 4096 {
        return Err("Service-control endpoint file is invalid.".to_string());
    }

    let endpoint: Endpoint = serde_json::from_slice(&content)
        .map_err(|error| format!("Service-control endpoint is invalid: {error}"))?;
    if endpoint.version == 0 || endpoint.version > SERVICE_PROTOCOL_VERSION {
        return Err("Service-control protocol version is unsupported.".to_string());
    }
    if endpoint.version < SERVICE_PROTOCOL_VERSION {
        if !is_legacy_protocol_command_compatible(&command) {
            return Err(format!(
                "GitManager core service protocol v{} is outdated; protocol v{} is required. Restart the required service.",
                endpoint.version,
                SERVICE_PROTOCOL_VERSION,
            ));
        }
        if !endpoint.address.trim().is_empty() {
            return send_legacy_tcp_status(&endpoint);
        }
        return send_legacy_local_status(&endpoint);
    }

    let expected_name = service_socket_name(&data_dir).0;
    if endpoint.name != expected_name {
        return Err("Service-control socket name does not match this user's GitManager data directory.".to_string());
    }

    let (connect_timeout, read_timeout) = match &command {
        ServiceCommand::Status
        | ServiceCommand::Shutdown
        | ServiceCommand::Suspend { .. }
        | ServiceCommand::Resume
        | ServiceCommand::RequestScan
        | ServiceCommand::RequestRemoteCheck => (Duration::from_secs(2), Duration::from_secs(3)),
        ServiceCommand::GetRepositoryItemProperties { .. }
        | ServiceCommand::CaptureRepositoryArchive { .. }
        | ServiceCommand::ListRepositoryArchives { .. }
        | ServiceCommand::RestoreRepositoryArchive { .. }
        | ServiceCommand::ConfigureArchiveCloudStorage { .. }
        | ServiceCommand::DisableArchiveCloudStorage { .. }
        | ServiceCommand::SyncArchiveCloudStorage { .. } => (Duration::from_secs(5), Duration::from_secs(600)),
        ServiceCommand::ConnectGitAccount { .. } => (Duration::from_secs(5), Duration::from_secs(300)),
        _ => (Duration::from_secs(5), Duration::from_secs(90)),
    };

    send_persistent_service_request(&endpoint, command, connect_timeout, read_timeout)
}

#[cfg(any(windows, test))]
fn service_pipe_server_identity_matches(pipe_server_pid: u32, reported_service_pid: u32) -> bool {
    pipe_server_pid > 1 && pipe_server_pid == reported_service_pid
}

fn send_service_command(command: ServiceCommand) -> Result<ServiceStatus, String> {
    send_service_request(command).map(|response| response.status)
}

pub fn load_service_account_cache() -> Result<serde_json::Value, String> {
    let response = send_service_request(ServiceCommand::LoadAccounts)?;
    response.data.ok_or_else(|| "The service returned no saved account metadata.".to_string())
}

pub fn save_service_account_cache(payload: serde_json::Value) -> Result<(), String> {
    send_service_request(ServiceCommand::SaveAccount { payload }).map(|_| ())
}

fn service_response_data(command: ServiceCommand, description: &str) -> Result<serde_json::Value, String> {
    let response = send_service_request(command)?;
    response.data.ok_or_else(|| format!("The core service returned no {description} payload."))
}

/// Sends a unified `repo` IPC query (`action: "repo"`) to `gitmanager.server`
/// to retrieve repository overview, files, file content, commits, authors,
/// pull requests, GitHub CLI settings, and local Git config settings.
pub fn service_query_repo(query: serde_json::Value) -> Result<serde_json::Value, String> {
	service_response_data(ServiceCommand::Repo { query }, "repository IPC query")
}

pub fn load_service_repository_overview(repo_path: String) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::InspectRepository { repo_path },
        "repository overview",
    )
}

pub fn load_service_commit_history(
    repo_path: String,
    offset: usize,
    limit: usize,
    branch_filter: Option<String>,
    search_query: Option<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::LoadCommitHistory {
            repo_path,
            offset,
            limit,
            branch_filter,
            search_query,
        },
        "commit history",
    )
}

pub fn load_service_commit_details(
    repo_path: String,
    oid: String,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::GetCommitDetails { repo_path, oid },
        "commit details",
    )
}

pub fn load_service_repository_files(
    repo_path: String,
    relative_path: Option<String>,
    source: String,
    branch: Option<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::ListRepositoryFiles {
            repo_path,
            relative_path,
            source,
            branch,
        },
        "repository directory",
    )
}

pub fn load_service_repository_item_properties(repo_path: String, relative_path: String) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::GetRepositoryItemProperties { repo_path, relative_path },
        "repository item properties",
    )
}

pub fn read_service_repository_file(
    repo_path: String,
    relative_path: String,
    source: String,
    branch: Option<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::ReadRepositoryFile {
            repo_path,
            relative_path,
            source,
            branch,
        },
        "repository file preview",
    )
}

pub fn service_save_conflict_resolution(
    repo_path: String, relative_path: String, content: String,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::SaveConflictResolution { repo_path, relative_path, content }, "conflict resolution")
}
pub fn service_preview_repository_pull(repo_path: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::PreviewRepositoryPull { repo_path }, "pull preview")
}
pub fn service_get_repository_changes(repo_path: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::GetRepositoryChanges { repo_path }, "repository changes")
}
pub fn service_read_repository_file_diff(
    repo_path: String, relative_path: String, staged: bool,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::ReadRepositoryFileDiff { repo_path, relative_path, staged }, "repository file diff")
}
pub fn service_fetch_repository_remote(
    repo_path: String, remote_name: String,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::FetchRepositoryRemote { repo_path, remote_name }, "remote fetch result")
}
pub fn service_stage_repository_paths(
    repo_path: String, paths: Vec<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::StageRepositoryPaths { repo_path, paths }, "staged changes")
}
pub fn service_unstage_repository_paths(
    repo_path: String, paths: Vec<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::UnstageRepositoryPaths { repo_path, paths }, "unstaged changes")
}
pub fn service_preview_repository_commit(repo_path: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::PreviewRepositoryCommit { repo_path }, "commit preview")
}
pub fn service_create_repository_commit(
    repo_path: String, message: String, expected_index_tree: String,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::CreateRepositoryCommit { repo_path, message, expected_index_tree }, "commit result")
}
pub fn service_delete_repository_path(
    repo_path: String, relative_path: String,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::DeleteRepositoryPath { repo_path, relative_path }, "deletion result")
}
pub fn service_prepare_and_pull_repository_update(
    repo_path: String,
    expected_branch: String,
    expected_local_oid: String,
    expected_remote_oid: String,
    expected_status_token: String,
    mode: String,
    stage_paths: Vec<String>,
    commit_message: String,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::PrepareAndPullRepositoryUpdate {
            repo_path, expected_branch, expected_local_oid, expected_remote_oid,
            expected_status_token, mode, stage_paths, commit_message,
        },
        "pull result",
    )
}
pub fn service_list_local_repository_branches(repo_path: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::ListLocalRepositoryBranches { repo_path }, "branch list")
}
pub fn service_switch_repository_branch(
    repo_path: String, branch_name: String,
) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::SwitchRepositoryBranch { repo_path, branch_name }, "branch switch result")
}

pub fn service_list_notifications() -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::ListNotifications, "notification history")
}
pub fn service_mark_notification_read(id: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::MarkNotificationRead { id }, "notification read update")
}
pub fn service_dismiss_notification(id: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::DismissNotification { id }, "notification dismissal")
}
pub fn service_mark_all_notifications_read() -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::MarkAllNotificationsRead, "bulk notification read update")
}

pub fn service_load_app_preferences() -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::LoadAppPreferences, "application preferences")
}
pub fn service_save_app_preferences(payload: serde_json::Value) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::SaveAppPreferences { payload }, "saved application preferences")
}

pub fn service_get_repository_index_generation() -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::GetRepositoryIndexGeneration, "repository index generation")
}
pub fn service_load_indexed_repositories(filter_mode: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::LoadIndexedRepositories { filter_mode }, "indexed repository snapshot")
}

#[cfg(all(feature = "account-storage", feature = "repository-data", feature = "notification-storage", feature = "preferences-storage", feature = "task-manager"))]
pub fn service_load_workspace_snapshot() -> Result<(ServiceStatus, serde_json::Value), String> {
    let response = send_service_request(ServiceCommand::LoadWorkspaceSnapshot)?;
    let data = response.data
        .ok_or_else(|| "The core service returned no workspace snapshot payload.".to_string())?;
    Ok((response.status, data))
}

pub fn service_load_repository_preferences(
    repo_path: String,
    repo_id: Option<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::LoadRepositoryPreferences { repo_path, repo_id },
        "repository preferences",
    )
}
pub fn service_save_repository_preferences(
    repo_path: String,
    payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::SaveRepositoryPreferences { repo_path, payload },
        "saved repository preferences",
    )
}

pub fn service_capture_repository_archive(
    repo_path: String, kind: String, archive_root: Option<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::CaptureRepositoryArchive { repo_path, kind, archive_root },
        "repository archive capture",
    )
}
pub fn service_list_repository_archives(
    repo_path: String, kind: Option<String>, archive_root: Option<String>,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::ListRepositoryArchives { repo_path, kind, archive_root },
        "repository archive list",
    )
}
pub fn service_restore_repository_archive(
    repo_path: String,
    destination_path: String,
    snapshot_id: String,
    kind: String,
    archive_root: Option<String>,
    confirm_replace: bool,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::RestoreRepositoryArchive {
            repo_path, destination_path, snapshot_id, kind, archive_root, confirm_replace,
        },
        "repository archive restore",
    )
}
pub fn service_get_archive_cloud_storage_info(archive_root: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::GetArchiveCloudStorageInfo { archive_root }, "archive cloud storage information")
}
pub fn service_configure_archive_cloud_storage(
    archive_root: String, provider_json: String,
) -> Result<serde_json::Value, String> {
    service_response_data(
        ServiceCommand::ConfigureArchiveCloudStorage { archive_root, provider_json },
        "archive cloud storage configuration",
    )
}
pub fn service_disable_archive_cloud_storage(archive_root: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::DisableArchiveCloudStorage { archive_root }, "archive cloud storage configuration")
}
pub fn service_sync_archive_cloud_storage(archive_root: String) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::SyncArchiveCloudStorage { archive_root }, "archive cloud storage synchronization")
}

pub fn service_detect_github_identity() -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::DetectGitHubIdentity, "GitHub CLI identity")
}
pub fn service_connect_git_account(payload: serde_json::Value) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::ConnectGitAccount { payload }, "connected provider account")
}

pub fn request_service_status() -> Result<ServiceStatus, String> {
    #[cfg(windows)]
    LAST_SERVICE_CONTROL_PEER_PID.store(0, Ordering::Release);

    let mut last_error = None;
    for attempt in 0..3 {
        match send_service_command(ServiceCommand::Status) {
            Ok(status) => return Ok(status),
            Err(error) => {
                last_error = Some(error);
                if attempt < 2 {
                    thread::sleep(Duration::from_millis(40 * (attempt + 1) as u64));
                }
            }
        }
    }
    Err(format!(
        "GitManager core service did not complete its authenticated status response after 3 attempts: {}",
        last_error.unwrap_or_else(|| "unknown service IPC error".to_string())
    ))
}

/// Requests a graceful, authenticated service shutdown. The service closes
/// its listener after acknowledging and exits after active IPC handlers drain.
pub fn request_service_shutdown() -> Result<ServiceStatus, String> {
    send_service_command(ServiceCommand::Shutdown)
}

/// Asks the required service process to refresh the persisted repository index.
/// The UI never performs the directory walk itself.
pub fn request_service_scan() -> Result<ServiceStatus, String> {
    send_service_command(ServiceCommand::RequestScan)
}

/// Requests an immediate remote-update check in the required service.
pub fn request_service_remote_check() -> Result<ServiceStatus, String> {
    send_service_command(ServiceCommand::RequestRemoteCheck)
}

/// Persists the suspension request before attempting IPC. If the service is
/// not running yet, its next startup loads the deadline and remains paused.
pub fn request_service_suspend(seconds: u64) -> Result<ServiceStatus, String> {
    let seconds = seconds.clamp(MIN_SUSPENSION_SECONDS, MAX_SUSPENSION_SECONDS);
    let until = SystemTime::now() + Duration::from_secs(seconds);
    let data_dir = gitmanager_data_dir()?;
    fs::create_dir_all(&data_dir)
        .map_err(|error| format!("Could not create service state directory: {error}"))?;
    let path = data_dir.join(SUSPENSION_FILE);
    let record = SuspensionRecord {
        suspended_until_unix_ms: Some(deadline_to_unix_ms(until)
            .map_err(|error| format!("Could not encode suspension deadline: {error}"))?),
    };
    write_private_json(&path, &record)
        .map_err(|error| format!("Could not queue background-service suspension: {error}"))?;

    match send_service_command(ServiceCommand::Suspend { seconds }) {
        Ok(status) => Ok(status),
        Err(error) => Ok(ServiceStatus {
            suspended: true,
            remaining_seconds: seconds,
            message: format!("Background-service suspension queued for {seconds} seconds; the service will observe the persisted state on its next poll: {error}"),
            service_generation: 0,
            process_id: 0,
            protocol_version: 0,
            remote_check_pending: false,
            remote_check_running: false,
            indexing: false,
        }),
    }
}

/// Persists activation first, so a service that starts after the UI can see
/// that it should be active rather than applying an old suspension request.
pub fn request_service_resume() -> Result<ServiceStatus, String> {
    let data_dir = gitmanager_data_dir()?;
    fs::create_dir_all(&data_dir)
        .map_err(|error| format!("Could not create service state directory: {error}"))?;
    let path = data_dir.join(SUSPENSION_FILE);
    write_private_json(&path, &SuspensionRecord { suspended_until_unix_ms: None })
        .map_err(|error| format!("Could not queue background-service activation: {error}"))?;

    match send_service_command(ServiceCommand::Resume) {
        Ok(status) => Ok(status),
        Err(error) => Ok(ServiceStatus {
            suspended: false,
            remaining_seconds: 0,
            message: format!("Background-service activation queued for its next control poll: {error}"),
            service_generation: 0,
            process_id: 0,
            protocol_version: 0,
            remote_check_pending: false,
            remote_check_running: false,
            indexing: false,
        }),
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct UiMessage {
    token: String,
    kind: String,
}

/// Called periodically by the Tauri frontend after it has mounted.
pub fn report_ui_heartbeat_from_env() -> Result<(), String> {
    send_ui_message_from_env("heartbeat")
}

/// Called when the Tauri event loop exits normally.
pub fn report_ui_shutdown_from_env() {
    let _ = send_ui_message_from_env("shutdown");
}

fn send_ui_message_from_env(kind: &str) -> Result<(), String> {
    let address = match std::env::var("GITMANAGER_CRASH_HELPER_ADDRESS") {
        Ok(value) => value,
        Err(_) => return Ok(()),
    };
    let token = std::env::var("GITMANAGER_CRASH_HELPER_TOKEN")
        .map_err(|_| "Crash-helper session token is missing.".to_string())?;
    let address: SocketAddr = address.parse()
        .map_err(|_| "Crash-helper session address is invalid.".to_string())?;
    if !address.ip().is_loopback() {
        return Err("Crash-helper endpoint is not a loopback address.".to_string());
    }

    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))
        .map_err(|error| format!("Crash helper is not reachable: {error}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok();
    let message = UiMessage { token, kind: kind.to_string() };
    let encoded = serde_json::to_vec(&message)
        .map_err(|error| format!("Could not encode UI heartbeat: {error}"))?;
    stream.write_all(&encoded)
        .map_err(|error| format!("Could not send UI heartbeat: {error}"))?;
    stream.shutdown(std::net::Shutdown::Write).ok();
    Ok(())
}

/// The internal child marker alone is insufficient: a normal user launch
/// cannot bypass the supervisor merely by supplying the same command-line flag.
pub fn is_supervised_child(args: &[std::ffi::OsString]) -> bool {
    args.iter().any(|argument| argument.to_string_lossy() == "--crash-helper-child")
        && std::env::var_os("GITMANAGER_CRASH_HELPER_ADDRESS").is_some()
        && std::env::var_os("GITMANAGER_CRASH_HELPER_TOKEN").is_some()
}

fn record_supervisor_start_failure(reason: &str) {
    let service_result = request_service_suspend(DEFAULT_SUSPENSION_SECONDS);
    append_incident(reason, 0, None, service_result);
}

pub fn report_supervisor_launch_failure(reason: &str) {
    // Persist the suspension intent even when the helper sidecar itself is
    // missing or cannot be started. The independent service observes the file.
    record_supervisor_start_failure(reason);
}

fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ))
        .unwrap_or(false)
}

/// Bypass the second-process UI supervisor in an explicitly requested or
/// debugger-attached session. This keeps Visual Studio attached to the real
/// WebView host instead of the launcher process waiting on crash_helper.
pub fn supervisor_should_bypass() -> bool {
    if env_flag_enabled("GITMANAGER_DISABLE_CRASH_SUPERVISOR") {
        return true;
    }

    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn IsDebuggerPresent() -> i32;
        }
        unsafe { IsDebuggerPresent() != 0 }
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Persist a service startup/readiness failure in crash_helper's incident
/// stream, including the latest service log tail.
pub fn report_service_start_failure(reason: &str) {
    append_incident(
        reason,
        std::process::id(),
        None,
        request_service_status(),
    );
}

fn launch_service_supervisor(helper: &Path, current_exe: &Path, ui_process_id: u32) -> Result<bool, String> {
    write_ui_connection_identity(current_exe, ui_process_id)?;
    let mut command = Command::new(helper);
    command
        .arg("--supervise-server")
        .arg(current_exe)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    configure_detached_command(&mut command);

    let mut process = command.spawn()
        .map_err(|error| format!("Could not start the GitManager service supervisor: {error}"))?;
    let stdout = process.stdout.take()
        .ok_or_else(|| "The GitManager service supervisor did not expose its startup channel.".to_string())?;
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    thread::Builder::new()
        .name("gitmanager-server-supervisor-startup".to_string())
        .spawn(move || {
            let mut reader = std::io::BufReader::new(stdout);
            let mut line = String::new();
            let result = reader.read_line(&mut line);
            let _ = sender.send(result.map(|count| (count, line)));
        })
        .map_err(|error| format!("Could not monitor service-supervisor startup: {error}"))?;

    match receiver.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok((count, line))) if count > 0 && line.trim() == "GITMANAGER_SERVICE_SUPERVISOR_READY" => {
            // Dropping Child does not terminate the detached monitor. It owns
            // its own lock and lifetime and continues after the UI exits.
            drop(process);
            Ok(true)
        }
        Ok(Ok((_count, line))) => {
            let _ = process.kill();
            let _ = process.wait();
            Err(format!("GitManager service supervisor failed during startup: {}", line.trim()))
        }
        Ok(Err(error)) => {
            let _ = process.kill();
            let _ = process.wait();
            Err(format!("Could not read service-supervisor startup status: {error}"))
        }
        Err(error) => {
            let status = process.try_wait().ok().flatten();
            if status.is_none() {
                let _ = process.kill();
                let _ = process.wait();
            }
            Err(format!("GitManager service supervisor did not become ready within 15 seconds: {error}"))
        }
    }
}

/// Start the independent core-service monitor before choosing the UI launch
/// mode. In a debugger-attached session the UI remains in this process, while
/// the service monitor still runs out-of-process and keeps its own lifetime.
pub fn launch_supervisor(current_exe: &Path, args: &[std::ffi::OsString]) -> Result<bool, String> {
    if is_supervised_child(args) {
        return Ok(false);
    }

    let helper = find_crash_helper(current_exe);

    // Keep Visual Studio attached to the real UI host in debugger sessions.
    // The service monitor still runs out-of-process and receives this UI PID.
    if supervisor_should_bypass() {
        if let Some(helper) = helper.as_ref() {
            if let Err(error) = launch_service_supervisor(helper, current_exe, std::process::id()) {
                if !cfg!(debug_assertions) {
                    return Err(error);
                }
                eprintln!("GitManager service supervisor could not start: {error}");
            }
        }
        return Ok(false);
    }

    let Some(helper) = helper else {
        return Ok(false);
    };

    let mut command = Command::new(helper);
    command
        .arg("--supervise")
        .arg(current_exe)
        .arg("--")
        .args(args)
        .env("GITMANAGER_UI_BUILD_SHA", SERVICE_BUILD_SHA);
    configure_detached_command(&mut command);
    let mut helper_process = command.spawn()
        .map_err(|error| format!("Could not start crash_helper: {error}"))?;

    // Keep the original GitManager process alive as the process-tree root.
    // crash_helper owns UI containment; the separate service monitor owns the
    // per-user data service and is deliberately not in that kill-on-close tree.
    let status = helper_process.wait()
        .map_err(|error| format!("Could not wait for crash_helper: {error}"))?;
    if !status.success() {
        return Err(format!("crash_helper exited unexpectedly with status {status}."));
    }
    Ok(true)
}


fn find_crash_helper(current_exe: &Path) -> Option<PathBuf> {
    let executable_dir = current_exe.parent()?;
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let triple = host_target_triple();

    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut directories = vec![
        executable_dir.to_path_buf(),
        executable_dir.join("resources"),
        executable_dir.join("Resources"),
        executable_dir.join("../Resources"),
        executable_dir.join("../resources"),
    ];

    // Linux packages may place Tauri resources outside the executable's
    // directory. Match the productName used by tauri.conf.json, while also
    // accepting normalized package-directory variants from distro tooling.
    #[cfg(target_os = "linux")]
    {
        const PRODUCT_DIRS: &[&str] = &["GitManager", "gitmanager", "git-manager"];

        if let Some(prefix) = executable_dir.parent() {
            for product in PRODUCT_DIRS {
                directories.push(prefix.join("lib").join(product));
            }
        }

        if let Some(app_dir) = std::env::var_os("APPDIR") {
            let app_resources = PathBuf::from(app_dir).join("usr").join("lib");
            for product in PRODUCT_DIRS {
                directories.push(app_resources.join(product));
            }
        }

        for product in PRODUCT_DIRS {
            directories.push(PathBuf::from("/usr/lib").join(product));
        }
    }

    let names = [
        format!("crash_helper{suffix}"),
        format!("crash_helper-{triple}{suffix}"),
    ];

    for directory in directories {
        for name in &names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if let Ok(entries) = fs::read_dir(&directory) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("crash_helper-") && name.ends_with(suffix) && entry.path().is_file() {
                    return Some(entry.path());
                }
            }
        }
    }
    None
}

fn find_core_service_executable(application: &Path) -> Option<PathBuf> {
    let executable_dir = application.parent()?;
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let triple = host_target_triple();
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut directories = vec![
        executable_dir.to_path_buf(),
        executable_dir.join("resources"),
        executable_dir.join("Resources"),
        executable_dir.join("../Resources"),
        executable_dir.join("../resources"),
    ];

    #[cfg(target_os = "linux")]
    {
        if let Some(prefix) = executable_dir.parent() {
            for product in ["GitManager", "gitmanager", "git-manager"] {
                directories.push(prefix.join("lib").join(product));
            }
        }
        if let Some(app_dir) = std::env::var_os("APPDIR") {
            let libraries = PathBuf::from(app_dir).join("usr").join("lib");
            for product in ["GitManager", "gitmanager", "git-manager"] {
                directories.push(libraries.join(product));
            }
        }
    }

    let names = [
        format!("gitmanager.server{suffix}"),
        format!("gitmanager.server-{triple}{suffix}"),
        format!("gitmanager-server{suffix}"),
        format!("gitmanager-server-{triple}{suffix}"),
    ];
    for directory in directories {
        for name in &names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if let Ok(entries) = fs::read_dir(&directory) {
            let mut candidates = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path.file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| {
                                (name.starts_with("gitmanager.server-")
                                    || name.starts_with("gitmanager-server-"))
                                    && name.ends_with(suffix)
                            })
                })
                .collect::<Vec<_>>();
            candidates.sort();
            if let Some(candidate) = candidates.into_iter().next() {
                return Some(candidate);
            }
        }
    }
    None
}

fn core_service_log_path() -> Result<PathBuf, String> {
    Ok(gitmanager_data_dir()?.join("log").join("service.log"))
}

fn core_service_log_tail() -> String {
    const MAX_TAIL_BYTES: u64 = 16 * 1024;
    let path = match core_service_log_path() {
        Ok(path) => path,
        Err(error) => return format!("Service log path unavailable: {error}"),
    };
    let mut file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return "The core service has not written a log yet.".to_string();
        }
        Err(error) => return format!("Could not open service log: {error}"),
    };
    let length = match file.metadata() {
        Ok(metadata) => metadata.len(),
        Err(error) => return format!("Could not inspect service log: {error}"),
    };
    let offset = length.saturating_sub(MAX_TAIL_BYTES);
    if let Err(error) = std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset)) {
        return format!("Could not seek service log: {error}");
    }
    let mut bytes = Vec::with_capacity((length - offset) as usize);
    if let Err(error) = file.read_to_end(&mut bytes) {
        return format!("Could not read service log: {error}");
    }
    let text = String::from_utf8_lossy(&bytes);
    text.lines().rev().take(32).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
}

fn read_bounded_log_tail(path: &Path, max_bytes: u64, max_lines: usize) -> io::Result<String> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let offset = length.saturating_sub(max_bytes);
    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset))?;
    let mut bytes = Vec::with_capacity((length - offset) as usize);
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .lines()
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Returns the most recent bounded crash_helper incidents for Task Center →
/// Service diagnostics. The JSONL records include the failure reason, exit
/// code, authenticated service status and a snapshot of the service log.
pub fn read_service_incident_tail() -> Result<String, String> {
    let path = gitmanager_data_dir()?.join("log").join("crash_helper.jsonl");
    match read_bounded_log_tail(&path, 16 * 1024, 24) {
        Ok(text) if text.trim().is_empty() => {
            Ok("No crash_helper incident records have been recorded.".to_string())
        }
        Ok(text) => Ok(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok("No crash_helper incident records have been recorded.".to_string())
        }
        Err(error) => Err(format!(
            "Could not read crash_helper incident history at {}: {error}",
            path.display()
        )),
    }
}

fn open_core_service_log_streams() -> Result<(Stdio, Stdio), String> {
    let path = core_service_log_path()?;
    let directory = path.parent()
        .ok_or_else(|| "GitManager service log path has no parent directory.".to_string())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create GitManager service log directory: {error}"))?;

    const SERVICE_LOG_LIMIT_BYTES: u64 = 4 * 1024 * 1024;
    if fs::metadata(&path)
        .map(|metadata| metadata.len() > SERVICE_LOG_LIMIT_BYTES)
        .unwrap_or(false)
    {
        let rotated = path.with_extension("log.1");
        if rotated.exists() {
            fs::remove_file(&rotated)
                .map_err(|error| format!("Could not remove previous service log: {error}"))?;
        }
        fs::rename(&path, &rotated)
            .map_err(|error| format!("Could not rotate GitManager service log: {error}"))?;
    }

    let output = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("Could not open GitManager service log: {error}"))?;
    let errors = output.try_clone()
        .map_err(|error| format!("Could not duplicate GitManager service log handle: {error}"))?;
    Ok((Stdio::from(output), Stdio::from(errors)))
}

/// Reads the PID recorded by the process that acquired the exclusive service lock.
/// A stale value is ignored whenever the kernel lock is not currently held.
#[cfg(feature = "task-manager")]
pub fn service_get_task_manager_snapshot() -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::GetTaskManagerSnapshot, "TaskManager snapshot")
}
#[cfg(feature = "task-manager")]
pub fn service_enqueue_repo_task(payload: serde_json::Value) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::EnqueueRepoTask { payload }, "queued TaskManager task")
}
#[cfg(feature = "task-manager")]
pub fn service_cancel_repo_task(task_id: u64) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::CancelRepoTask { task_id }, "TaskManager cancellation result")
}
#[cfg(feature = "task-manager")]
pub fn service_reorder_repo_task(repo_key: String, task_id: u64) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::ReorderRepoTask { repo_key, task_id }, "TaskManager reorder result")
}
#[cfg(feature = "task-manager")]
pub fn service_set_task_queue_paused(paused: bool) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::SetTaskQueuePaused { paused }, "TaskManager queue state")
}
#[cfg(feature = "task-manager")]
pub fn service_revert_history_task(task_id: u64) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::RevertHistoryTask { task_id }, "TaskManager undo result")
}
#[cfg(feature = "task-manager")]
pub fn service_redo_history_task(task_id: u64) -> Result<serde_json::Value, String> {
    service_response_data(ServiceCommand::RedoHistoryTask { task_id }, "TaskManager redo result")
}

pub fn service_control_lock_owner_pid() -> Option<u32> {
    let path = gitmanager_data_dir().ok()?.join(LOCK_FILE);
    let mut value = String::new();
    File::open(path).ok()?.read_to_string(&mut value).ok()?;
    let pid = value.trim().parse::<u32>().ok()?;
    (pid > 1).then_some(pid)
}

/// Returns the kernel-reported server PID from this process's most recent
/// Status pipe connection. It is useful when a pre-metadata service
/// holds the lock but its lock file does not contain a PID.
pub fn service_control_peer_pid() -> Option<u32> {
    #[cfg(windows)]
    {
        let pid = LAST_SERVICE_CONTROL_PEER_PID.load(Ordering::Acquire);
        (pid > 1).then_some(pid)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Checks the kernel-enforced service lock without trusting the owner PID file.
/// Any inspection error fails closed so startup cannot create a duplicate.
pub fn service_control_lock_is_held() -> bool {
    let path = match gitmanager_data_dir() {
        Ok(directory) => directory.join(LOCK_FILE),
        Err(_) => return true,
    };
    let file = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    match file.try_lock_exclusive() {
        Ok(()) => {
            let _ = FileExt::unlock(&file);
            false
        }
        Err(_) => true,
    }
}

fn core_service_ready() -> bool {
    request_service_status()
        .map(|status| {
            status.service_generation >= SERVICE_GENERATION
                && status.protocol_version >= SERVICE_PROTOCOL_VERSION
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UiConnectionIdentity {
    process_id: u32,
    build_sha: String,
    application_path: String,
}

fn ui_connection_identity_path() -> Result<PathBuf, String> {
    Ok(gitmanager_data_dir()?.join(UI_CONNECTION_FILE))
}

fn write_ui_connection_identity(application: &Path, process_id: u32) -> Result<(), String> {
    if process_id <= 1 {
        return Err("Refusing to publish an invalid GitManager UI process ID.".to_string());
    }
    let ui_build_sha = std::env::var("GITMANAGER_UI_BUILD_SHA")
        .unwrap_or_else(|_| SERVICE_BUILD_SHA.to_string());
    if ui_build_sha != SERVICE_BUILD_SHA {
        return Err(format!(
            "crash_helper build identity mismatch (UI {ui_build_sha}, helper {SERVICE_BUILD_SHA}); rebuild the sidecars together."
        ));
    }
    let application_path = fs::canonicalize(application)
        .map_err(|error| format!("Could not resolve the main GitManager binary path: {error}"))?;
    let identity = UiConnectionIdentity {
        process_id,
        build_sha: ui_build_sha,
        application_path: application_path.to_string_lossy().into_owned(),
    };
    let path = ui_connection_identity_path()?;
    write_private_json(&path, &identity)
        .map_err(|error| format!("Could not publish the UI IPC identity: {error}"))
}

fn read_ui_connection_identity() -> Option<UiConnectionIdentity> {
    let path = ui_connection_identity_path().ok()?;
    let bytes = fs::read(path).ok()?;
    if bytes.len() > 16 * 1024 {
        return None;
    }
    let identity: UiConnectionIdentity = serde_json::from_slice(&bytes).ok()?;
    if identity.process_id <= 1 || identity.build_sha != SERVICE_BUILD_SHA {
        return None;
    }
    let application = PathBuf::from(&identity.application_path);
    if !process_executable_matches(identity.process_id, &application).ok()? {
        return None;
    }
    Some(identity)
}

/// Validates the UI identity supplied to the service IPC startup mode.
/// The build SHA is compiled into both executables; the OS process image query
/// verifies that the PID currently refers to the supplied main binary.
pub fn validate_service_client_identity(
    process_id: u32,
    build_sha: &str,
    application: &Path,
) -> Result<(), String> {
    if process_id <= 1 {
        return Err("The UI process ID is invalid.".to_string());
    }
    if build_sha != SERVICE_BUILD_SHA {
        return Err(format!(
            "UI/service build identity mismatch (UI {build_sha}, service {SERVICE_BUILD_SHA})."
        ));
    }
    let expected = fs::canonicalize(application)
        .map_err(|error| format!("Could not resolve the supplied main binary path: {error}"))?;
    if !process_executable_matches(process_id, &expected)? {
        return Err(format!(
            "PID {process_id} is not running the supplied GitManager binary path."
        ));
    }
    Ok(())
}

fn process_executable_matches(process_id: u32, expected: &Path) -> Result<bool, String> {
    #[cfg(windows)]
    {
        return windows_process::process_image_path_matches(process_id, expected);
    }
    #[cfg(target_os = "linux")]
    {
        let actual = fs::read_link(format!("/proc/{process_id}/exe"))
            .map_err(|error| format!("Could not inspect UI process {process_id}: {error}"))?;
        let actual = fs::canonicalize(&actual).unwrap_or(actual);
        let expected = fs::canonicalize(expected).unwrap_or_else(|_| expected.to_path_buf());
        return Ok(actual == expected);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut buffer = vec![0u8; 4096];
        let length = unsafe {
            proc_pidpath(
                process_id as i32,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
            )
        };
        if length <= 0 {
            return Err(format!("Could not inspect UI process {process_id} executable path."));
        }
        let actual = PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..length as usize]));
        let actual = fs::canonicalize(&actual).unwrap_or(actual);
        let expected = fs::canonicalize(expected).unwrap_or_else(|_| expected.to_path_buf());
        return Ok(actual == expected);
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (process_id, expected);
        Err("This platform cannot verify the UI executable identity.".to_string())
    }
}

#[cfg(target_os = "macos")]
#[link(name = "proc")]
extern "C" {
    fn proc_pidpath(pid: i32, buffer: *mut std::ffi::c_void, buffersize: u32) -> i32;
}

fn spawn_core_service_process(executable: &Path) -> Result<Child, String> {
    let (stdout, stderr) = open_core_service_log_streams()?;
    let mut command = Command::new(executable);
    command.arg("--ipc");
    if let Some(identity) = read_ui_connection_identity() {
        command.arg(format!(
            "-connect={}-{}-{}",
            identity.process_id,
            identity.build_sha,
            identity.application_path,
        ));
    }
    command.stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // The service must survive UI containment and UI shutdown.
        command.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    command.spawn().map_err(|error| {
        format!(
            "Could not start GitManager core service at {}: {error}",
            executable.display()
        )
    })
}

fn stop_obsolete_service_process(pid: u32, expected_executable: Option<&Path>) -> bool {
    if pid <= 1 || pid == std::process::id() {
        return false;
    }

    #[cfg(windows)]
    {
        let Some(expected_executable) = expected_executable else {
            return false;
        };
        windows_process::terminate_if_image_matches(pid, expected_executable)
            .unwrap_or(false)
    }

    #[cfg(unix)]
    {
        let _ = expected_executable;
        Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

const EXTERNAL_SERVICE_PEER_RECOVERY_GRACE: Duration = Duration::from_secs(8);
const EXTERNAL_SERVICE_LOCK_RECOVERY_GRACE: Duration = Duration::from_secs(45);

fn external_service_lock_recovery_due(
    since: Instant,
    now: Instant,
    kernel_peer_observed: bool,
) -> bool {
    let grace = if kernel_peer_observed {
        EXTERNAL_SERVICE_PEER_RECOVERY_GRACE
    } else {
        EXTERNAL_SERVICE_LOCK_RECOVERY_GRACE
    };
    now.saturating_duration_since(since) >= grace
}

fn restart_delay(attempts: u32) -> Duration {
    // Bound exponential backoff so a repeatedly failing worker cannot spin.
    let seconds = 2u64.saturating_pow(attempts.min(4)).min(30);
    Duration::from_secs(seconds)
}

struct CoreServiceSupervisor {
    executable: Option<PathBuf>,
    child: Option<Child>,
    child_started_at: Option<Instant>,
    unhealthy_since: Option<Instant>,
    lock_unhealthy_since: Option<Instant>,
    lock_owner_pid: Option<u32>,
    restart_attempts: u32,
    lock_warning_recorded: bool,
    next_restart: Instant,
    last_health_check: Instant,
}

impl CoreServiceSupervisor {
    fn new(application: &Path) -> Self {
        let mut supervisor = Self {
            executable: find_core_service_executable(application),
            child: None,
            child_started_at: None,
            unhealthy_since: None,
            lock_unhealthy_since: None,
            lock_owner_pid: None,
            restart_attempts: 0,
            lock_warning_recorded: false,
            next_restart: std::time::Instant::now(),
            last_health_check: std::time::Instant::now(),
        };
        supervisor.ensure_started("GitManager startup");
        supervisor
    }

    fn stop_obsolete_instance(&mut self) -> bool {
        let status = match request_service_status() {
            Ok(status) => status,
            Err(_) => return false,
        };

        if status.service_generation >= SERVICE_GENERATION
            && status.protocol_version >= SERVICE_PROTOCOL_VERSION
        {
            return true;
        }

        if status.process_id <= 1 || status.process_id == std::process::id() {
            return false;
        }

        let pid = status.process_id;
        append_incident(
            &format!(
                "Found an older GitManager core service (generation {}, protocol {}). Replacing authenticated process {pid}.",
                status.service_generation,
                status.protocol_version,
            ),
            pid,
            None,
            Ok(status),
        );

        if !stop_obsolete_service_process(pid, self.executable.as_deref()) {
            return false;
        }

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match request_service_status() {
                Ok(current)
                    if current.service_generation >= SERVICE_GENERATION
                        && current.protocol_version >= SERVICE_PROTOCOL_VERSION =>
                {
                    return true;
                }
                Ok(current) if current.process_id == pid => {}
                Err(_) => return false,
                _ => {}
            }
            thread::sleep(Duration::from_millis(100));
        }
        false
    }

    fn ensure_started(&mut self, reason: &str) {
        if core_service_ready() {
            self.unhealthy_since = None;
            self.lock_unhealthy_since = None;
            self.lock_owner_pid = None;
            self.restart_attempts = 0;
            self.lock_warning_recorded = false;
            return;
        }

        // A separately launched or previous-install service may still own
        // the OS lock while its named-pipe response is broken. Do not spawn a
        // duplicate; give the owner a recovery grace, then terminate only the
        // PID recorded under that same kernel-enforced lock.
        if self.child.is_none() && service_control_lock_is_held() {
            // The pipe's kernel-reported server PID is the fallback for
            // pre-metadata services whose lock file is empty or malformed.
            let peer_pid = service_control_peer_pid();
            // Preserve this observation across diagnostic status probes below:
            // diagnostics may fail to reconnect and clear the most recent PID.
            let observed_peer_pid = peer_pid;
            let recorded_owner_pid = service_control_lock_owner_pid();
            // Prefer the live pipe's kernel identity. Retain the lock-file PID
            // only as a fallback when no pipe connection could be established.
            let owner_pid = peer_pid.or(recorded_owner_pid);
            if self.lock_owner_pid != owner_pid {
                self.lock_owner_pid = owner_pid;
                self.lock_unhealthy_since = Some(Instant::now());
                self.lock_warning_recorded = false;
            }
            let unhealthy_since = *self
                .lock_unhealthy_since
                .get_or_insert_with(Instant::now);

            if !self.lock_warning_recorded {
                append_incident(
                    &format!(
                        "The GitManager core-service lock is held by an existing process (PID {}). Its authenticated IPC endpoint is not completing status responses. crash_helper will wait before attempting bounded recovery.",
                        owner_pid.map(|pid| pid.to_string()).unwrap_or_else(|| "unknown".to_string())
                    ),
                    owner_pid.unwrap_or(0),
                    None,
                    Err("Authenticated service status probe did not complete.".to_string()),
                );
                self.lock_warning_recorded = true;
            }

            if let Some(pid) = owner_pid.filter(|pid| *pid > 1 && *pid != std::process::id()) {
                if external_service_lock_recovery_due(
                    unhealthy_since,
                    Instant::now(),
                    observed_peer_pid.is_some(),
                ) && Instant::now() >= self.next_restart
                {
                    // The PID file is only trusted while the kernel lock is
                    // held. Re-read both immediately before terminating to
                    // avoid acting on a stale PID after an ownership change.
                    let recorded_owner = service_control_lock_owner_pid();
                    let connected_peer = service_control_peer_pid().or(observed_peer_pid);
                    let same_owner = service_control_lock_is_held()
                        && match (recorded_owner, connected_peer) {
                            (Some(recorded_pid), Some(peer_pid)) => {
                                recorded_pid == pid && peer_pid == pid
                            }
                            (Some(recorded_pid), None) => recorded_pid == pid,
                            (None, Some(peer_pid)) => peer_pid == pid,
                            (None, None) => false,
                        };
                    if same_owner {
                        append_incident(
                            &format!(
                                "The external GitManager core service PID {pid} held the exclusive service lock for at least {} seconds without answering authenticated IPC. Attempting bounded recovery.\n{}",
                                unhealthy_since.elapsed().as_secs(),
                                core_service_log_tail()
                            ),
                            pid,
                            None,
                            Err("Authenticated service status probe did not complete.".to_string()),
                        );

                        let termination_requested = stop_obsolete_service_process(pid, self.executable.as_deref());
                        let lock_path = gitmanager_data_dir()
                            .ok()
                            .map(|directory| directory.join(LOCK_FILE));
                        #[cfg_attr(not(unix), allow(unused_mut))]
                        let mut lock_released = lock_path.as_deref().is_some_and(|path| {
                            wait_for_exclusive_lock_release(path, Duration::from_secs(4))
                        });

                        #[cfg(unix)]
                        if !lock_released
                            && service_control_lock_is_held()
                            && service_control_lock_owner_pid() == Some(pid)
                        {
                            let _ = force_terminate_service_process(pid);
                            lock_released = lock_path.as_deref().is_some_and(|path| {
                                wait_for_exclusive_lock_release(path, Duration::from_secs(2))
                            });
                        }

                        if lock_released {
                            append_incident(
                                &format!(
                                    "The unresponsive external GitManager service PID {pid} released its lock; crash_helper will start a fresh service instance. Termination command accepted: {termination_requested}."
                                ),
                                pid,
                                None,
                                Err("External service was stopped after its IPC health grace expired.".to_string()),
                            );
                            self.lock_owner_pid = None;
                            self.lock_unhealthy_since = None;
                            self.lock_warning_recorded = false;
                            self.restart_attempts = self.restart_attempts.saturating_add(1);
                            self.next_restart = Instant::now() + Duration::from_secs(2);
                        } else {
                            append_incident(
                                &format!(
                                    "crash_helper could not release the service lock held by external PID {pid}. It will not start a duplicate. Termination command accepted: {termination_requested}.\n{}",
                                    core_service_log_tail()
                                ),
                                pid,
                                None,
                                Err("Authenticated service status probe did not complete.".to_string()),
                            );
                            self.lock_unhealthy_since = Some(Instant::now());
                            self.restart_attempts = self.restart_attempts.saturating_add(1);
                            self.next_restart = Instant::now() + restart_delay(self.restart_attempts);
                        }
                    } else {
                        // Another process released or replaced the lock while
                        // the health check was in flight. Never kill that PID.
                        self.lock_owner_pid = None;
                        self.lock_unhealthy_since = None;
                        self.lock_warning_recorded = false;
                    }
                }
            }
            return;
        }
        self.lock_owner_pid = None;
        self.lock_unhealthy_since = None;
        self.lock_warning_recorded = false;

        // A current instance may have become reachable after the first
        // health probe timed out. Treat that authenticated response as ready;
        // never launch a duplicate merely because the first probe was transient.
        if self.stop_obsolete_instance() {
            return;
        }

        // End the borrow before mutating self.child; Child::try_wait only
        // needs to be sampled once per supervisor tick.
        let child_state = self.child.as_mut().map(|child| {
            let pid = child.id();
            (pid, child.try_wait())
        });
        if let Some((pid, result)) = child_state {
            match result {
                Ok(None) => return,
                Ok(Some(_)) => {
                    self.child = None;
                    self.child_started_at = None;
                    self.unhealthy_since = None;
                }
                Err(error) => {
                    append_incident(
                        &format!("Could not query GitManager core service process: {error}"),
                        pid,
                        None,
                        request_service_status(),
                    );
                    self.child = None;
                    self.child_started_at = None;
                    self.unhealthy_since = None;
                    self.restart_attempts = self.restart_attempts.saturating_add(1);
                    self.next_restart = Instant::now() + restart_delay(self.restart_attempts);
                }
            }
        }

        if Instant::now() < self.next_restart {
            return;
        }
        let Some(executable) = self.executable.as_ref() else {
            append_incident(
                "crash_helper could not locate the packaged gitmanager.server executable",
                0,
                None,
                request_service_status(),
            );
            self.restart_attempts = self.restart_attempts.saturating_add(1);
            self.next_restart = Instant::now() + restart_delay(self.restart_attempts);
            return;
        };

        match spawn_core_service_process(executable) {
            Ok(child) => {
                eprintln!(
                    "crash_helper: started GitManager core service (pid {}).",
                    child.id()
                );
                self.child = Some(child);
                self.child_started_at = Some(Instant::now());
                self.unhealthy_since = None;
                self.next_restart = Instant::now() + Duration::from_secs(3);
            }
            Err(error) => {
                append_incident(
                    &format!(
                        "crash_helper could not start GitManager core service during {reason}: {error}\n{}",
                        core_service_log_tail()
                    ),
                    0,
                    None,
                    request_service_status(),
                );
                self.restart_attempts = self.restart_attempts.saturating_add(1);
                self.next_restart = Instant::now() + restart_delay(self.restart_attempts);
            }
        }
    }

    fn tick(&mut self) {
        let child_state = self.child.as_mut().map(|child| {
            let pid = child.id();
            (pid, child.try_wait())
        });
        if let Some((pid, result)) = child_state {
            match result {
                Ok(Some(status)) => {
                    self.child = None;
                    self.child_started_at = None;
                    self.unhealthy_since = None;
                    if !core_service_ready() {
                        append_incident(
                            &format!(
                                "GitManager core service exited unexpectedly ({status}).\n{}",
                                core_service_log_tail()
                            ),
                            pid,
                            status.code(),
                            request_service_status(),
                        );
                        self.restart_attempts = self.restart_attempts.saturating_add(1);
                        self.next_restart = Instant::now() + restart_delay(self.restart_attempts);
                    } else {
                        self.restart_attempts = 0;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    append_incident(
                        &format!(
                            "crash_helper could not query GitManager core service process: {error}\n{}",
                            core_service_log_tail()
                        ),
                        pid,
                        None,
                        request_service_status(),
                    );
                    self.child = None;
                    self.child_started_at = None;
                    self.unhealthy_since = None;
                    self.restart_attempts = self.restart_attempts.saturating_add(1);
                    self.next_restart = Instant::now() + restart_delay(self.restart_attempts);
                }
            }
        }

        if self.last_health_check.elapsed() >= Duration::from_secs(5) {
            self.last_health_check = Instant::now();

            if core_service_ready() {
                self.unhealthy_since = None;
                self.lock_unhealthy_since = None;
                self.lock_owner_pid = None;
                self.restart_attempts = 0;
                self.lock_warning_recorded = false;
                return;
            }

            if let Some(pid) = self.child.as_ref().map(Child::id) {
                let since = *self.unhealthy_since.get_or_insert_with(Instant::now);
                let started = self.child_started_at.unwrap_or(since);
                let grace = if started.elapsed() < Duration::from_secs(45) {
                    Duration::from_secs(45)
                } else {
                    Duration::from_secs(20)
                };

                if since.elapsed() >= grace {
                    let mut child = match self.child.take() {
                        Some(child) => child,
                        None => return,
                    };
                    append_incident(
                        &format!(
                            "GitManager core service PID {pid} remained alive but did not answer authenticated health checks for {} seconds. Terminating the unresponsive child.\n{}",
                            since.elapsed().as_secs(),
                            core_service_log_tail()
                        ),
                        pid,
                        None,
                        request_service_status(),
                    );
                    let _ = child.kill();
                    let _ = child.wait();
                    self.child_started_at = None;
                    self.unhealthy_since = None;
                    self.restart_attempts = self.restart_attempts.saturating_add(1);
                    self.next_restart = Instant::now() + restart_delay(self.restart_attempts);
                }
            } else {
                self.ensure_started("service health recovery");
            }
        }
    }
}

fn host_target_triple() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => "unknown",
    }
}

fn configure_detached_command(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Keep the helper in the launched GitManager process tree. Job Object
        // containment below remains the mechanism that terminates the UI.
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
}

fn configure_supervised_ui_command(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        // The visible UI remains a descendant of crash_helper.exe. Its Job
        // Object is still the authoritative crash-containment boundary.
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
}

fn take_disable_webview_gpu_flag(arguments: &mut Vec<std::ffi::OsString>) -> bool {
    let flag = std::ffi::OsStr::new("--disable-webview-gpu");
    let disabled = arguments.iter().any(|argument| argument.as_os_str() == flag);
    arguments.retain(|argument| argument.as_os_str() != flag);
    disabled
}

fn configure_webview_gpu_mode(command: &mut Command, disabled: bool) {
    #[cfg(windows)]
    if disabled {
        let existing = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
        let arguments = if existing.split_whitespace().any(|argument| argument == "--disable-gpu") {
            existing
        } else if existing.trim().is_empty() {
            "--disable-gpu".to_string()
        } else {
            format!("{} --disable-gpu", existing.trim())
        };
        command.env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", arguments);
    }

    #[cfg(not(windows))]
    {
        let _ = (command, disabled);
    }
}

fn attach_ui_process(pid: u32) -> Result<ProcessContainment, String> {
    #[cfg(windows)]
    {
        windows_process::attach_and_resume(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        Ok(ProcessContainment)
    }
}

/// Release only the supervised UI process group. On Windows, dropping the
/// containment handle closes a kill-on-job-close Job Object; on Unix, the UI
/// owns a dedicated process group. The background service is never included.
fn terminate_ui_tree(pid: u32, containment: ProcessContainment) {
    #[cfg(windows)]
    {
        let _ = pid;
        drop(containment);
    }
    #[cfg(unix)]
    {
        let group = -(pid as libc::pid_t);
        unsafe {
            let _ = libc::kill(group, libc::SIGTERM);
        }
        thread::sleep(Duration::from_millis(750));
        unsafe {
            let _ = libc::kill(group, libc::SIGKILL);
        }
        drop(containment);
    }
}

fn gitmanager_data_dir() -> Result<PathBuf, String> {
    let local_data = dirs::data_local_dir()
        .ok_or_else(|| "Could not resolve the user's local application-data directory.".to_string())?;
    Ok(local_data.join(DATA_ROOT).join("data").join("GitManager"))
}

/// Atomically replaces `path` with `temporary` on Windows (Windows 7–11) so
/// concurrent readers never observe a missing `service-control.json` file.
#[cfg(windows)]
fn replace_file_atomically(temporary: &Path, target: &Path) -> std::io::Result<()> {
	use std::os::windows::ffi::OsStrExt;

	const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
	const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

	#[link(name = "kernel32")]
	extern "system" {
		fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
	}

	let src_wide: Vec<u16> = temporary
		.as_os_str()
		.encode_wide()
		.chain(std::iter::once(0))
		.collect();
	let dst_wide: Vec<u16> = target
		.as_os_str()
		.encode_wide()
		.chain(std::iter::once(0))
		.collect();

	let moved = unsafe {
		MoveFileExW(
			src_wide.as_ptr(),
			dst_wide.as_ptr(),
			MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
		)
	};
	if moved == 0 {
		return Err(std::io::Error::last_os_error());
	}
	Ok(())
}

fn write_private_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent)?;
	}
	let temporary = path.with_extension(format!("tmp-{}", Uuid::new_v4()));
	{
		let mut file = OpenOptions::new().create_new(true).write(true).open(&temporary)?;
		serde_json::to_writer(&mut file, value).map_err(std::io::Error::other)?;
		file.sync_all()?;
	}
	set_private_permissions(&temporary)?;
	#[cfg(windows)]
	{
		if let Err(error) = replace_file_atomically(&temporary, path) {
			let _ = fs::remove_file(&temporary);
			return Err(error);
		}
	}
	#[cfg(not(windows))]
	{
		fs::rename(&temporary, path)?;
	}
	Ok(())
}

fn set_private_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn timestamp_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn append_incident(reason: &str, pid: u32, exit_code: Option<i32>, service_result: Result<ServiceStatus, String>) {
    let id = Uuid::new_v4().to_string();
    let service = match service_result {
        Ok(status) => serde_json::json!({
            "suspended": status.suspended,
            "remainingSeconds": status.remaining_seconds,
            "message": status.message
        }),
        Err(error) => serde_json::json!({ "error": error }),
    };
    let incident = serde_json::json!({
        "incidentId": id,
        "timestampUnixMs": timestamp_ms(),
        "process": { "pid": pid, "executable": "git-manager" },
        "reason": reason,
        "exitCode": exit_code.map(|code| format!("0x{:08X}", code as u32)),
        "service": service,
        "serviceLogTail": core_service_log_tail()
    });

    if let Ok(data_dir) = gitmanager_data_dir() {
        let log_dir = data_dir.join("log");
        if fs::create_dir_all(&log_dir).is_ok() {
            let path = log_dir.join("crash_helper.jsonl");
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = writeln!(file, "{incident}");
                let _ = file.flush();
                let _ = set_private_permissions(&path);
            }
            let incidents = log_dir.join("incidents");
            if fs::create_dir_all(&incidents).is_ok() {
                let path = incidents.join(format!("incident-{id}.json"));
                if let Ok(mut file) = File::create(&path) {
                    let _ = serde_json::to_writer_pretty(&mut file, &incident);
                    let _ = file.flush();
                    let _ = set_private_permissions(&path);
                }
            }
        }
    }
}

fn read_ui_message(stream: TcpStream) -> Option<UiMessage> {
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    let mut bytes = Vec::new();
    stream.take(MAX_MESSAGE_BYTES).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 >= MAX_MESSAGE_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(windows)]
fn suppress_windows_application_error_dialogs() {
    // These process error-mode flags are inherited by the UI child process.
    // SEM_NOGPFAULTERRORBOX suppresses the Windows Error Reporting dialog;
    // SEM_FAILCRITICALERRORS prevents critical-error message boxes.
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }

    unsafe {
        let _previous = SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
}

#[cfg(not(windows))]
fn suppress_windows_application_error_dialogs() {}

fn run_supervisor(arguments: Vec<std::ffi::OsString>) -> i32 {
    suppress_windows_application_error_dialogs();
    if arguments.len() < 2 {
        return 2;
    }
    let application = PathBuf::from(&arguments[0]);
    let separator = arguments.iter().position(|argument| argument.to_string_lossy() == "--");
    let mut app_args = separator
        .map(|index| arguments.iter().skip(index + 1).cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let disable_webview_gpu = take_disable_webview_gpu_flag(&mut app_args);

    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(error) => {
            record_supervisor_start_failure(&format!("Could not open UI heartbeat listener: {error}"));
            return 2;
        }
    };
    if let Err(error) = listener.set_nonblocking(true) {
        record_supervisor_start_failure(&format!("Could not configure UI heartbeat listener: {error}"));
        return 2;
    }
    let address = match listener.local_addr() {
        Ok(address) => address.to_string(),
        Err(error) => {
            record_supervisor_start_failure(&format!("Could not resolve UI heartbeat listener address: {error}"));
            return 2;
        }
    };
    let token = Uuid::new_v4().to_string();

    let mut child_command = Command::new(&application);
    child_command
        .args(app_args)
        .arg("--crash-helper-child")
        .env("GITMANAGER_CRASH_HELPER_ADDRESS", &address)
        .env("GITMANAGER_CRASH_HELPER_TOKEN", &token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_webview_gpu_mode(&mut child_command, disable_webview_gpu);
    configure_supervised_ui_command(&mut child_command);

    let mut child: Child = match child_command.spawn() {
        Ok(child) => child,
        Err(error) => {
            record_supervisor_start_failure(&format!("Could not start GitManager UI: {error}"));
            return 1;
        }
    };

    let pid = child.id();
    let containment = match attach_ui_process(pid) {
        Ok(containment) => containment,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            record_supervisor_start_failure(&format!(
                "Could not safely contain the GitManager UI process: {error}"
            ));
            return 1;
        }
    };
    let helper_executable = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            record_supervisor_start_failure(&format!("Could not resolve crash_helper executable: {error}"));
            return 1;
        }
    };
    if let Err(error) = launch_service_supervisor(&helper_executable, &application, pid) {
        let _ = child.kill();
        let _ = child.wait();
        record_supervisor_start_failure(&format!("Could not start the independent GitManager service monitor: {error}"));
        return 1;
    }

    let started = Instant::now();
    let mut last_heartbeat: Option<Instant> = None;
    let mut stale_since: Option<Instant> = None;
    let mut suspended = false;
    let mut clean_shutdown = false;

    loop {
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if let Some(message) = read_ui_message(stream) {
                        if message.token == token {
                            match message.kind.as_str() {
                                "heartbeat" => {
                                    let first_heartbeat = last_heartbeat.is_none();
                                    last_heartbeat = Some(Instant::now());
                                    stale_since = None;
                                    if suspended || first_heartbeat {
                                        let reason = if suspended {
                                            "UI heartbeat recovered; service resumed"
                                        } else {
                                            "UI became responsive; service activated"
                                        };
                                        append_incident(reason, pid, None, request_service_resume());
                                        suspended = false;
                                    }
                                }
                                "shutdown" => {
                                    clean_shutdown = true;
                                    stale_since = None;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                terminate_ui_tree(pid, containment);
                if !status.success() {
                    append_incident(
                        "GitManager UI exited unexpectedly",
                        pid,
                        status.code(),
                        request_service_suspend(DEFAULT_SUSPENSION_SECONDS)
                    );
                }
                return 0;
            }
            Ok(None) => {}
            Err(error) => {
                let service_result = request_service_suspend(DEFAULT_SUSPENSION_SECONDS);
                append_incident(&format!("Could not query GitManager UI process: {error}"), pid, None, service_result);
                terminate_ui_tree(pid, containment);
                let _ = child.kill();
                let _ = child.wait();
                return 1;
            }
        }

        let stale = !clean_shutdown && match last_heartbeat {
            Some(last) => last.elapsed() > UI_HEARTBEAT_TIMEOUT,
            None => started.elapsed() > UI_STARTUP_GRACE,
        };
        if stale {
            if stale_since.is_none() {
                append_incident(
                    if last_heartbeat.is_some() {
                        "GitManager UI heartbeat stopped; service temporarily suspended"
                    } else {
                        "GitManager UI did not become responsive during startup; service temporarily suspended"
                    },
                    pid,
                    None,
                    request_service_suspend(DEFAULT_SUSPENSION_SECONDS)
                );
                suspended = true;
                stale_since = Some(Instant::now());
            } else if stale_since.is_some_and(|since| since.elapsed() >= UI_RECOVERY_GRACE) {
                terminate_ui_tree(pid, containment);
                let _ = child.kill();
                let status = child.wait().ok();
                append_incident(
                    "GitManager UI remained unresponsive and was terminated by crash_helper",
                    pid,
                    status.and_then(|value| value.code()),
                    request_service_suspend(DEFAULT_SUSPENSION_SECONDS)
                );
                return 0;
            }
        }
        thread::sleep(SUPERVISOR_POLL);
    }
}

#[cfg(any(windows, test))]
fn windows_process_open_failure_means_running(error_code: u32) -> bool {
    // OpenProcess reports ERROR_INVALID_PARAMETER for a PID that no longer
    // exists. Access denied and other failures remain conservative: they do
    // not prove that the target process has exited.
    const ERROR_INVALID_PARAMETER: u32 = 87;
    error_code != ERROR_INVALID_PARAMETER
}

fn service_process_is_running(pid: u32) -> bool {
    if pid <= 1 {
        return false;
    }

    #[cfg(windows)]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;

        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> *mut std::ffi::c_void;
            fn GetExitCodeProcess(process: *mut std::ffi::c_void, exit_code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
            fn GetLastError() -> u32;
        }

        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return windows_process_open_failure_means_running(unsafe { GetLastError() });
        }
        let mut exit_code = 0u32;
        let queried = unsafe { GetExitCodeProcess(handle, &mut exit_code) } != 0;
        unsafe {
            CloseHandle(handle);
        }
        !queried || exit_code == STILL_ACTIVE
    }

    #[cfg(unix)]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(true)
    }
}

fn terminate_service_process(pid: u32) -> bool {
    if pid <= 1 || pid == std::process::id() {
        return false;
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("taskkill.exe")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    #[cfg(unix)]
    {
        Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

#[cfg(unix)]
fn force_terminate_service_process(pid: u32) -> bool {
    Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn request_service_supervisor_stop() -> Result<(), String> {
    let data_dir = gitmanager_data_dir()?;
    fs::create_dir_all(&data_dir)
        .map_err(|error| format!("Could not create GitManager service state directory: {error}"))?;
    let marker = data_dir.join(SERVICE_SHUTDOWN_FILE);
    fs::write(&marker, format!("{}\n", timestamp_ms()))
        .map_err(|error| format!("Could not signal the GitManager service supervisor: {error}"))?;
    set_private_permissions(&marker)
        .map_err(|error| format!("Could not secure the service-supervisor shutdown signal: {error}"))
}

fn clear_service_supervisor_stop() -> Result<(), String> {
    let marker = gitmanager_data_dir()?.join(SERVICE_SHUTDOWN_FILE);
    match fs::remove_file(marker) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Could not clear the previous service-supervisor shutdown signal: {error}")),
    }
}

fn wait_for_exclusive_lock_release(lock_path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let lock_file = match OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)
        {
            Ok(file) => file,
            Err(_) => return false,
        };

        match lock_file.try_lock_exclusive() {
            Ok(()) => {
                let _ = FileExt::unlock(&lock_file);
                return true;
            }
            Err(_) if Instant::now() >= deadline => return false,
            Err(_) => thread::sleep(Duration::from_millis(75)),
        }
    }
}

fn wait_for_service_supervisor_exit(timeout: Duration) -> bool {
    let lock_path = match gitmanager_data_dir() {
        Ok(directory) => directory.join(SERVICE_SUPERVISOR_LOCK_FILE),
        Err(_) => return false,
    };
    wait_for_exclusive_lock_release(&lock_path, timeout)
}

fn service_supervisor_stop_requested() -> bool {
    gitmanager_data_dir()
        .map(|directory| directory.join(SERVICE_SHUTDOWN_FILE).is_file())
        .unwrap_or(false)
}

fn supervised_service_process_is_running(
    supervisor: &mut CoreServiceSupervisor,
    pid: u32,
) -> bool {
    // On Unix, kill -0 can still succeed for a zombie until its parent reaps
    // it. This monitor owns the Child handle, so poll try_wait first and reap
    // the child before deciding whether the installer can replace crash_helper.
    let child_state = supervisor.child.as_mut().map(|child| {
        let child_pid = child.id();
        (child_pid, child.try_wait())
    });

    match child_state {
        Some((child_pid, Ok(Some(_status)))) => {
            supervisor.child = None;
            supervisor.child_started_at = None;
            supervisor.unhealthy_since = None;
            if child_pid == pid {
                return false;
            }
        }
        Some((child_pid, Ok(None))) if child_pid == pid => return true,
        Some((child_pid, Err(error))) if child_pid == pid => {
            append_incident(
                &format!(
                    "crash_helper could not reap GitManager core service PID {child_pid} during installer shutdown: {error}"
                ),
                child_pid,
                None,
                request_service_status(),
            );
            // An uncertain wait result is not proof that replacement is safe.
            return true;
        }
        _ => {}
    }

    service_process_is_running(pid)
}

fn run_service_supervisor(arguments: Vec<std::ffi::OsString>) -> i32 {
    suppress_windows_application_error_dialogs();
    let Some(application) = arguments.first().map(PathBuf::from) else {
        eprintln!("crash_helper: --supervise-server requires the GitManager executable path.");
        return 2;
    };

    let data_dir = match gitmanager_data_dir() {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("crash_helper: could not resolve the per-user data directory: {error}");
            return 2;
        }
    };
    if let Err(error) = fs::create_dir_all(&data_dir) {
        eprintln!("crash_helper: could not create the per-user service directory: {error}");
        return 2;
    }

    let lock_path = data_dir.join(SERVICE_SUPERVISOR_LOCK_FILE);
    let lock_file = match OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&lock_path) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("crash_helper: could not open the service-supervisor lock: {error}");
            return 2;
        }
    };
    if lock_file.try_lock_exclusive().is_err() {
        // The kernel lock proves another service monitor is alive. Its child
        // health is a separate concern: the existing monitor owns recovery,
        // and this launcher must not time out and fall back to spawning a
        // duplicate service from the UI process.
        println!("GITMANAGER_SERVICE_SUPERVISOR_READY");
        let _ = std::io::stdout().flush();
        return 0;
    }

    if let Err(error) = clear_service_supervisor_stop() {
        eprintln!("crash_helper: {error}");
        return 2;
    }

    let mut supervisor = CoreServiceSupervisor::new(&application);
    println!("GITMANAGER_SERVICE_SUPERVISOR_READY");
    let _ = std::io::stdout().flush();

    let mut shutdown_started: Option<Instant> = None;
    let mut shutdown_pid: Option<u32> = None;
    loop {
        if service_supervisor_stop_requested() {
            let started = *shutdown_started.get_or_insert_with(Instant::now);
            if shutdown_pid.is_none() {
                shutdown_pid = request_service_status().ok().map(|status| status.process_id);
                if shutdown_pid.is_none() {
                    shutdown_pid = supervisor.child.as_ref().map(Child::id);
                }
            }

            let process_running = shutdown_pid
                .filter(|pid| *pid > 1)
                .map(|pid| supervised_service_process_is_running(&mut supervisor, pid))
                .unwrap_or(false);
            if !process_running || started.elapsed() >= Duration::from_secs(25) {
                return if process_running { 1 } else { 0 };
            }
            // Shutdown is being handled by the authenticated one-shot helper.
            // Never restart the service while an installer is replacing it.
            thread::sleep(Duration::from_millis(100));
            continue;
        }

        shutdown_started = None;
        shutdown_pid = None;
        supervisor.tick();
        thread::sleep(SUPERVISOR_POLL);
    }
}

fn run_stop_service_command() -> i32 {
    if let Err(error) = request_service_supervisor_stop() {
        eprintln!("crash_helper: could not signal the independent service monitor: {error}");
        return 1;
    }
    let initial = match request_service_status() {
        Ok(status) => status,
        Err(error) => {
            eprintln!(
                "crash_helper: no authenticated service endpoint is reachable ({error}); requesting the installer's current-user process cleanup fallback."
            );
            return 1;
        }
    };

    let pid = initial.process_id;
    if pid <= 1 || pid == std::process::id() {
        eprintln!(
            "crash_helper: refusing to stop GitManager service because its authenticated status did not include a safe process ID."
        );
        return 1;
    }

    eprintln!("crash_helper: requesting a short service suspension before installer shutdown.");
    let _ = request_service_suspend(30);

    // Let an active repository scan or remote check finish before stopping.
    // This is bounded; an unresponsive worker cannot block installation forever.
    let quiesce_deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < quiesce_deadline {
        match request_service_status() {
            Ok(status) if status.process_id != pid => {
                eprintln!("crash_helper: service ownership changed during installer shutdown; refusing to stop a different process.");
                let _ = request_service_resume();
                return 1;
            }
            Ok(status) if !status.indexing && !status.remote_check_running => break,
            Ok(_) => thread::sleep(Duration::from_millis(150)),
            Err(_) => break,
        }
    }

    let mut stopped = false;
    if request_service_shutdown().is_ok() {
        eprintln!("crash_helper: graceful shutdown acknowledged; waiting for service requests to drain.");
        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline {
            if !service_process_is_running(pid) {
                stopped = true;
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    if !stopped {
        eprintln!("crash_helper: graceful shutdown was unsupported or timed out; terminating authenticated service PID {pid}.");
        let _ = terminate_service_process(pid);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if !service_process_is_running(pid) {
                stopped = true;
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }

        #[cfg(unix)]
        if !stopped {
            let _ = force_terminate_service_process(pid);
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if !service_process_is_running(pid) {
                    stopped = true;
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }

    if stopped {
        // The service process has exited, but its independent crash_helper
        // monitor may still hold this executable open until it observes the
        // shutdown marker and releases its ownership lock. Do not tell NSIS
        // that replacement is safe until that monitor has exited too.
        if !wait_for_service_supervisor_exit(Duration::from_secs(5)) {
            eprintln!(
                "crash_helper: the core service stopped, but its supervisor did not release its lock within 5 seconds."
            );
            let _ = request_service_resume();
            return 1;
        }
    }

    // Clear the temporary suspension record even after the service exits.
    let _ = request_service_resume();

    if stopped {
        eprintln!("crash_helper: GitManager core service and monitor stopped.");
        0
    } else {
        eprintln!("crash_helper: GitManager core service did not stop within the installer deadline.");
        1
    }
}

pub fn run_helper_from_args() -> i32 {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    if arguments.first().is_some_and(|argument| argument.to_string_lossy() == "--supervise") {
        run_supervisor(arguments.into_iter().skip(1).collect())
    } else if arguments.first().is_some_and(|argument| matches!(argument.to_string_lossy().as_ref(), "--supervise-server" | "--supervise-service")) {
        run_service_supervisor(arguments.into_iter().skip(1).collect())
    } else if arguments.first().is_some_and(|argument| matches!(argument.to_string_lossy().as_ref(), "--stop-server" | "--stop-service")) {
        run_stop_service_command()
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::{
        reserve_service_request_slot, ServiceCommand, ServiceRequest, ServiceState,
        SuspensionRecord, DEFAULT_SUSPENSION_SECONDS, MAX_CONCURRENT_SERVICE_REQUESTS,
        MAX_SUSPENSION_SECONDS, MIN_SUSPENSION_SECONDS, SERVICE_GENERATION,
    };
    use super::Uuid;
    use fs2::FileExt;
    use std::fs::{self, OpenOptions};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime};

    #[test]
    fn windows_service_probe_distinguishes_missing_pids_from_access_denied() {
        assert!(
            !super::windows_process_open_failure_means_running(87),
            "ERROR_INVALID_PARAMETER means the PID no longer exists"
        );
        assert!(
            super::windows_process_open_failure_means_running(5),
            "ERROR_ACCESS_DENIED must not be treated as proof that the process exited"
        );
        assert!(
            super::windows_process_open_failure_means_running(6),
            "unexpected OpenProcess failures remain conservative"
        );
    }

    #[test]
    fn service_supervisor_reaps_its_exited_child_during_installer_shutdown() {
        let executable = std::env::current_exe().expect("resolve test executable");
        let child = std::process::Command::new(executable)
            .arg("--list")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn short-lived child process");
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(500));

        let mut supervisor = super::CoreServiceSupervisor {
            executable: None,
            child: Some(child),
            child_started_at: Some(std::time::Instant::now()),
            unhealthy_since: None,
            lock_unhealthy_since: None,
            lock_owner_pid: None,
            restart_attempts: 0,
            lock_warning_recorded: false,
            next_restart: std::time::Instant::now(),
            last_health_check: std::time::Instant::now(),
        };

        assert!(
            !super::supervised_service_process_is_running(&mut supervisor, pid),
            "the monitor must reap its exited child instead of waiting on a Unix zombie"
        );
        assert!(supervisor.child.is_none());
    }

    #[test]
    fn installer_shutdown_waits_for_the_service_supervisor_lock_to_be_released() {
        let root = std::env::temp_dir()
            .join(format!("gitmanager-server-supervisor-lock-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create supervisor lock fixture directory");
        let path = root.join("service-supervisor.lock");
        let owner = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .expect("open supervisor lock fixture");
        owner.try_lock_exclusive().expect("acquire supervisor lock fixture");

        assert!(
            !super::wait_for_exclusive_lock_release(&path, Duration::from_millis(30)),
            "installer shutdown must not report success while the monitor still owns its lock"
        );

        FileExt::unlock(&owner).expect("release supervisor lock fixture");
        assert!(
            super::wait_for_exclusive_lock_release(&path, Duration::from_millis(200)),
            "installer shutdown should continue once the monitor releases its lock"
        );
        drop(owner);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn bounded_incident_tail_returns_only_the_newest_records() {
        let root = std::env::temp_dir()
            .join(format!("gitmanager-incident-tail-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create incident fixture directory");
        let path = root.join("crash_helper.jsonl");
        fs::write(&path, "incident-one\nincident-two\nincident-three\n")
            .expect("write incident fixture");

        let tail = super::read_bounded_log_tail(&path, 1024, 2)
            .expect("read incident tail");
        assert_eq!(tail, "incident-two\nincident-three");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn external_service_lock_recovery_uses_peer_identity_for_shorter_grace() {
        let started = std::time::Instant::now();
        assert!(
            !super::external_service_lock_recovery_due(
                started,
                started + Duration::from_secs(7),
                true,
            ),
            "a kernel-identified service must receive a short health grace"
        );
        assert!(
            super::external_service_lock_recovery_due(
                started,
                started + Duration::from_secs(8),
                true,
            ),
            "a persistently unresponsive kernel-identified peer becomes recoverable"
        );
        assert!(
            !super::external_service_lock_recovery_due(
                started,
                started + Duration::from_secs(44),
                false,
            ),
            "a metadata-only PID must retain the longer conservative grace"
        );
        assert!(
            super::external_service_lock_recovery_due(
                started,
                started + Duration::from_secs(45),
                false,
            ),
            "a persistently unresponsive metadata-only owner becomes recoverable"
        );
    }

    #[test]
    fn crash_helper_locates_the_core_service_beside_the_application() {
        let root = std::env::temp_dir()
            .join(format!("gitmanager-core-sidecar-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create sidecar fixture");
        let application = root.join(if cfg!(windows) { "gitmanager.exe" } else { "gitmanager" });
        let sidecar = root.join(if cfg!(windows) {
            "gitmanager.server.exe"
        } else {
            "gitmanager.server"
        });
        fs::write(&sidecar, b"fixture").expect("write service sidecar fixture");

        assert_eq!(
            super::find_core_service_executable(&application),
            Some(sidecar.clone()),
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_service_status_defaults_to_generation_zero() {
        let legacy = serde_json::json!({
            "suspended": false,
            "remaining_seconds": 0,
            "message": "legacy worker"
        });
        let status: super::ServiceStatus =
            serde_json::from_value(legacy).expect("deserialize legacy status");
        assert_eq!(status.service_generation, 0);
        assert!(!status.remote_check_pending);
        assert!(!status.remote_check_running);
    }

    #[test]
    fn new_service_status_reports_the_required_generation() {
        let path = std::env::temp_dir()
            .join(format!("gitmanager-server-generation-{}.json", Uuid::new_v4()));
        let status = ServiceState::load(path.clone()).status("test");
        assert_eq!(status.service_generation, SERVICE_GENERATION);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn graceful_shutdown_uses_the_authenticated_service_protocol() {
        let request = ServiceRequest {
            token: "installer-token".to_string(),
            command: ServiceCommand::Shutdown,
        };
        let encoded = serde_json::to_value(request).expect("encode shutdown request");
        assert_eq!(encoded["token"], "installer-token");
        assert_eq!(encoded["command"]["action"], "shutdown");
    }

    #[test]
    fn account_storage_commands_use_the_versioned_authenticated_protocol() {
        let save = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::SaveAccount {
                payload: serde_json::json!({
                    "metadata": { "provider": "github", "account_login": "example" },
                    "repositories": []
                }),
            },
        };
        let encoded_save = serde_json::to_value(save).expect("encode account save request");
        assert_eq!(encoded_save["token"], "test-token");
        assert_eq!(encoded_save["command"]["action"], "save_account");
        assert!(encoded_save["command"].get("payload").is_some());
        assert!(encoded_save["command"]["payload"].get("access_token").is_none());

        let load = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::LoadAccounts,
        };
        let encoded_load = serde_json::to_value(load).expect("encode account load request");
        assert_eq!(encoded_load["command"]["action"], "load_accounts");
    }

    #[test]
    fn service_status_exposes_repository_indexing_state() {
        let mut status = super::ServiceStatus::default();
        status.indexing = true;
        let encoded = serde_json::to_value(status).expect("encode service status");
        assert_eq!(encoded["indexing"], true);
    }

    #[test]
    fn legacy_endpoint_json_defaults_to_tcp_compatibility_fields() {
        let endpoint: super::Endpoint = serde_json::from_str(
            r#"{"version":3,"address":"127.0.0.1:41234","token":"legacy-token"}"#,
        ).expect("decode a protocol-v3 endpoint");
        assert_eq!(endpoint.version, 3);
        assert!(endpoint.name.is_empty());
        assert_eq!(endpoint.address, "127.0.0.1:41234");
        assert_eq!(endpoint.token, "legacy-token");
    }

    #[test]
    fn windows_style_nonblocking_frame_reader_preserves_partial_reads() {
        struct IntermittentReader {
            bytes: Vec<u8>,
            offset: usize,
            block_next: bool,
        }

        impl std::io::Read for IntermittentReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.block_next {
                    self.block_next = false;
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                self.block_next = true;
                let remaining = &self.bytes[self.offset..];
                let count = remaining.len().min(buffer.len()).min(3);
                if count == 0 {
                    return Ok(0);
                }
                buffer[..count].copy_from_slice(&remaining[..count]);
                self.offset += count;
                Ok(count)
            }
        }

        let payload = br#"{"action":"status"}"#;
        let mut encoded = Vec::new();
        super::write_service_frame(&mut encoded, payload).expect("encode test frame");
        let mut reader = IntermittentReader {
            bytes: encoded,
            offset: 0,
            block_next: true,
        };

        let decoded = super::read_service_frame_with_timeout(
            &mut reader,
            Duration::from_secs(1),
        ).expect("read frame despite temporary WouldBlock");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn windows_nonblocking_pipe_waits_through_temporary_zero_byte_reads() {
        struct DelayedReader {
            bytes: Vec<u8>,
            offset: usize,
            empty_reads: usize,
        }

        impl std::io::Read for DelayedReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.empty_reads > 0 {
                    self.empty_reads -= 1;
                    return Ok(0);
                }
                let remaining = &self.bytes[self.offset..];
                let count = remaining.len().min(buffer.len()).min(4);
                if count == 0 {
                    return Ok(0);
                }
                buffer[..count].copy_from_slice(&remaining[..count]);
                self.offset += count;
                Ok(count)
            }
        }

        let payload = br#"{"action":"status"}"#;
        let mut encoded = Vec::new();
        super::write_service_frame(&mut encoded, payload).expect("encode test frame");
        let mut reader = DelayedReader {
            bytes: encoded,
            offset: 0,
            empty_reads: 4,
        };

        let decoded = super::read_service_frame_with_timeout(
            &mut reader,
            Duration::from_secs(1),
        ).expect("temporary zero-byte reads must not be mistaken for a closed pipe");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn nonblocking_service_ipc_returns_a_bounded_timeout() {
        struct StalledReader;
        impl std::io::Read for StalledReader {
            fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }

        let error = super::read_service_frame_with_timeout(
            &mut StalledReader,
            Duration::from_millis(20),
        ).expect_err("a stalled pipe must time out instead of hanging");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn service_connect_identity_matches_the_running_executable() {
        let executable = std::env::current_exe().expect("current test executable");
        super::validate_service_client_identity(
            std::process::id(),
            super::SERVICE_BUILD_SHA,
            &executable,
        ).expect("current process identity should validate");
        assert!(super::validate_service_client_identity(
            std::process::id(),
            "not-the-build-sha",
            &executable,
        ).is_err());
    }

    #[test]
    fn persistent_service_session_echoes_request_ids_and_authenticates_requests() {
        let persistence_path = std::env::temp_dir()
            .join(format!("gitmanager-session-test-{}.json", Uuid::new_v4()));
        let state = ServiceState::load(persistence_path.clone());
        let scan_requested = std::sync::atomic::AtomicBool::new(false);
        let remote_check_requested = std::sync::atomic::AtomicBool::new(false);
        let remote_check_running = std::sync::atomic::AtomicBool::new(false);
        let indexing = std::sync::atomic::AtomicBool::new(false);
        let request = super::ServiceSessionRequest {
            request_id: 73,
            request: ServiceRequest {
                token: "session-auth-token".to_string(),
                command: ServiceCommand::Status,
            },
        };
        let frame = serde_json::to_vec(&request).expect("encode persistent session request");
        let (response, shutdown) = super::dispatch_service_session_frame(
            Ok(frame),
            "session-auth-token",
            &state,
            &scan_requested,
            &remote_check_requested,
            &remote_check_running,
            &indexing,
        );
        assert!(!shutdown);
        let response: super::ServiceSessionResponse = serde_json::from_slice(
            &response.expect("persistent session response frame")
        ).expect("decode persistent session response");
        assert_eq!(response.request_id, 73);
        assert!(response.response.ok);
        assert_eq!(response.response.status.process_id, std::process::id());
        let _ = fs::remove_file(persistence_path);
    }

    #[test]
    fn service_ipc_frames_round_trip_with_a_bounded_length_prefix() {
        let payload = br#"{"token":"abc","command":{"action":"status"}}"#;
        let mut encoded = Vec::new();
        super::write_service_frame(&mut encoded, payload).expect("write IPC frame");
        assert_eq!(&encoded[..4], &(payload.len() as u32).to_be_bytes());

        let mut cursor = std::io::Cursor::new(encoded);
        let decoded = super::read_service_frame(&mut cursor).expect("read IPC frame");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn service_ipc_frame_reader_rejects_oversized_payloads() {
        let mut frame = (super::MAX_MESSAGE_BYTES as u32).to_be_bytes().to_vec();
        let mut cursor = std::io::Cursor::new(std::mem::take(&mut frame));
        let error = super::read_service_frame(&mut cursor).expect_err("oversized IPC frame should fail");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn service_local_socket_names_are_stable_and_per_user() {
        let first = super::service_socket_name(std::path::Path::new("/home/alice/GitManager"));
        let same = super::service_socket_name(std::path::Path::new("/home/alice/GitManager"));
        let other = super::service_socket_name(std::path::Path::new("/home/bob/GitManager"));
        assert_eq!(first.0, same.0);
        assert_ne!(first.0, other.0);
        #[cfg(windows)]
        assert!(first.0.starts_with(r"\\.\pipe\kastrick-gitmanager-"));
        #[cfg(unix)]
        {
            assert!(first.0.starts_with("/tmp/kastrick-gitmanager-"));
            assert!(first.1.is_some());
        }
    }

    #[test]
    fn legacy_protocol_is_allowed_only_for_status_negotiation() {
        assert!(super::is_legacy_protocol_command_compatible(&ServiceCommand::Status));
        assert!(!super::is_legacy_protocol_command_compatible(&ServiceCommand::LoadAccounts));
        assert!(!super::is_legacy_protocol_command_compatible(
            &ServiceCommand::GetRepositoryIndexGeneration
        ));
    }

    #[test]
    fn legacy_service_response_defaults_to_empty_data_payload() {
        let legacy = serde_json::json!({
            "ok": true,
            "status": {
                "suspended": false,
                "remaining_seconds": 0,
                "message": "legacy worker"
            },
            "error": null
        });
        let response: super::ServiceResponse =
            serde_json::from_value(legacy).expect("deserialize legacy service response");
        assert!(response.ok);
        assert!(response.data.is_none());
        assert_eq!(response.status.service_generation, 0);
        assert!(!response.status.indexing);
    }

    #[test]
    fn service_control_request_slots_are_bounded_and_released() {
        let active = AtomicUsize::new(0);
        for expected in 1..=MAX_CONCURRENT_SERVICE_REQUESTS {
            assert!(reserve_service_request_slot(&active));
            assert_eq!(active.load(Ordering::Acquire), expected);
        }
        assert!(!reserve_service_request_slot(&active));
        active.fetch_sub(1, Ordering::Release);
        assert!(reserve_service_request_slot(&active));
        assert_eq!(active.load(Ordering::Acquire), MAX_CONCURRENT_SERVICE_REQUESTS);
    }

    #[test]
    fn repository_data_commands_use_bounded_versioned_request_shapes() {
        let overview = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::InspectRepository {
                repo_path: "/workspace/repository".to_string(),
            },
        };
        let overview = serde_json::to_value(overview).expect("encode repository overview request");
        assert_eq!(overview["command"]["action"], "inspect_repository");
        assert_eq!(overview["command"]["repo_path"], "/workspace/repository");

        let history = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::LoadCommitHistory {
                repo_path: "/workspace/repository".to_string(),
                offset: 50,
                limit: 50,
                branch_filter: Some("feature/topic".to_string()),
                search_query: Some("needle".to_string()),
            },
        };
        let history = serde_json::to_value(history).expect("encode commit history request");
        assert_eq!(history["command"]["action"], "load_commit_history");
        assert_eq!(history["command"]["offset"], 50);
        assert_eq!(history["command"]["limit"], 50);
        assert_eq!(history["command"]["branch_filter"], "feature/topic");
        assert_eq!(history["command"]["search_query"], "needle");

        let details = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::GetCommitDetails {
                repo_path: "/workspace/repository".to_string(),
                oid: "0123456789abcdef".to_string(),
            },
        };
        let details = serde_json::to_value(details).expect("encode commit details request");
        assert_eq!(details["command"]["action"], "get_commit_details");
        assert_eq!(details["command"]["oid"], "0123456789abcdef");

        let list_files = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::ListRepositoryFiles {
                repo_path: "/workspace/repository".to_string(),
                relative_path: Some("src".to_string()),
                source: "remote".to_string(),
                branch: Some("origin/main".to_string()),
            },
        };
        let list_files = serde_json::to_value(list_files).expect("encode repository file list request");
        assert_eq!(list_files["command"]["action"], "list_repository_files");
        assert_eq!(list_files["command"]["relative_path"], "src");
        assert_eq!(list_files["command"]["source"], "remote");
        assert_eq!(list_files["command"]["branch"], "origin/main");

        let read_file = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::ReadRepositoryFile {
                repo_path: "/workspace/repository".to_string(),
                relative_path: "src/main.rs".to_string(),
                source: "local".to_string(),
                branch: None,
            },
        };
        let read_file = serde_json::to_value(read_file).expect("encode repository file read request");
        assert_eq!(read_file["command"]["action"], "read_repository_file");
        let repo_query = serde_json::to_value(ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::Repo {
                query: serde_json::json!({
                    "userName": "kate-alt-69",
                    "repoName": "GitManager",
                    "target": "crates/gitmanager-ui",
                    "getAll": true
                }),
            },
        })
        .expect("serialize repo IPC command");
        assert_eq!(repo_query["command"]["action"], "repo");
        assert_eq!(read_file["command"]["relative_path"], "src/main.rs");
    }

    #[test]
    fn preference_and_repository_index_commands_use_stable_wire_names() {
        let requests = vec![
            ServiceCommand::LoadAppPreferences,
            ServiceCommand::SaveAppPreferences {
                payload: serde_json::json!({
                    "scanRoots": ["/workspace"],
                    "maxScanDepth": 8,
                    "firstRunComplete": true
                }),
            },
            ServiceCommand::GetRepositoryIndexGeneration,
            ServiceCommand::LoadIndexedRepositories {
                filter_mode: "grouped".to_string(),
            },
        ];
        let expected = [
            "load_app_preferences",
            "save_app_preferences",
            "get_repository_index_generation",
            "load_indexed_repositories",
        ];
        for (command, action) in requests.into_iter().zip(expected) {
            let request = ServiceRequest {
                token: "authenticated-test-token".to_string(),
                command,
            };
            let encoded = serde_json::to_value(request).expect("encode service storage request");
            assert_eq!(encoded["token"], "authenticated-test-token");
            assert_eq!(encoded["command"]["action"], action);
        }
    }

    #[test]
    fn provider_sync_commands_use_stable_service_wire_names() {
        let requests = vec![
            ServiceCommand::DetectGitHubIdentity,
            ServiceCommand::ConnectGitAccount {
                payload: serde_json::json!({
                    "provider": "github",
                    "username_or_host": "octocat",
                    "access_token": "ephemeral-test-token"
                }),
            },
        ];
        let expected = ["detect_github_identity", "connect_git_account"];
        for (command, action) in requests.into_iter().zip(expected) {
            let request = ServiceRequest {
                token: "authenticated-test-token".to_string(),
                command,
            };
            let encoded = serde_json::to_value(request).expect("encode provider sync request");
            assert_eq!(encoded["token"], "authenticated-test-token");
            assert_eq!(encoded["command"]["action"], action);
        }
    }

    #[test]
    fn archive_commands_use_stable_service_wire_names() {
        let requests = vec![
            ServiceCommand::CaptureRepositoryArchive {
                repo_path: "/workspace/repo".to_string(), kind: "local".to_string(),
                archive_root: Some("/archive".to_string()),
            },
            ServiceCommand::ListRepositoryArchives {
                repo_path: "/workspace/repo".to_string(), kind: None,
                archive_root: Some("/archive".to_string()),
            },
            ServiceCommand::RestoreRepositoryArchive {
                repo_path: "/workspace/repo".to_string(), destination_path: "/restore".to_string(),
                snapshot_id: "snapshot-1".to_string(), kind: "local".to_string(),
                archive_root: Some("/archive".to_string()), confirm_replace: true,
            },
            ServiceCommand::GetArchiveCloudStorageInfo { archive_root: "/archive".to_string() },
            ServiceCommand::ConfigureArchiveCloudStorage {
                archive_root: "/archive".to_string(), provider_json: "{}".to_string(),
            },
            ServiceCommand::DisableArchiveCloudStorage { archive_root: "/archive".to_string() },
            ServiceCommand::SyncArchiveCloudStorage { archive_root: "/archive".to_string() },
        ];
        let expected = [
            "capture_repository_archive", "list_repository_archives", "restore_repository_archive",
            "get_archive_cloud_storage_info", "configure_archive_cloud_storage",
            "disable_archive_cloud_storage", "sync_archive_cloud_storage",
        ];
        for (command, action) in requests.into_iter().zip(expected) {
            let request = ServiceRequest {
                token: "authenticated-test-token".to_string(),
                command,
            };
            let encoded = serde_json::to_value(request).expect("encode archive service request");
            assert_eq!(encoded["token"], "authenticated-test-token");
            assert_eq!(encoded["command"]["action"], action);
        }
    }

    #[test]
    fn repository_preference_commands_use_stable_wire_names() {
        let requests = vec![
            ServiceCommand::LoadRepositoryPreferences {
                repo_path: "/workspace/repo".to_string(),
                repo_id: Some("local::repo-id".to_string()),
            },
            ServiceCommand::SaveRepositoryPreferences {
                repo_path: "/workspace/repo".to_string(),
                payload: serde_json::json!({
                    "autoUpdate": false,
                    "cleanerExcludePatterns": ["target"]
                }),
            },
        ];
        let expected = ["load_repository_preferences", "save_repository_preferences"];
        for (command, action) in requests.into_iter().zip(expected) {
            let request = ServiceRequest {
                token: "authenticated-test-token".to_string(),
                command,
            };
            let encoded = serde_json::to_value(request).expect("encode repository preference request");
            assert_eq!(encoded["token"], "authenticated-test-token");
            assert_eq!(encoded["command"]["action"], action);
            assert_eq!(encoded["command"]["repo_path"], "/workspace/repo");
        }
    }

    #[test]
    fn notification_commands_use_stable_service_wire_names() {
        let requests = vec![
            ServiceCommand::ListNotifications,
            ServiceCommand::MarkNotificationRead { id: "notification-1".to_string() },
            ServiceCommand::DismissNotification { id: "notification-2".to_string() },
            ServiceCommand::MarkAllNotificationsRead,
        ];
        let expected = [
            "list_notifications",
            "mark_notification_read",
            "dismiss_notification",
            "mark_all_notifications_read",
        ];
        for (command, action) in requests.into_iter().zip(expected) {
            let request = ServiceRequest {
                token: "authenticated-test-token".to_string(),
                command,
            };
            let encoded = serde_json::to_value(request).expect("encode notification IPC request");
            assert_eq!(encoded["token"], "authenticated-test-token");
            assert_eq!(encoded["command"]["action"], action);
        }
    }

    #[test]
    fn worktree_and_commit_commands_use_stable_service_wire_names() {
        let requests = vec![
            ServiceCommand::SaveConflictResolution {
                repo_path: "/repo".to_string(), relative_path: "src/main.rs".to_string(), content: "fixed".to_string(),
            },
            ServiceCommand::PreviewRepositoryPull { repo_path: "/repo".to_string() },
            ServiceCommand::GetRepositoryChanges { repo_path: "/repo".to_string() },
            ServiceCommand::ReadRepositoryFileDiff {
                repo_path: "/repo".to_string(), relative_path: "src/main.rs".to_string(), staged: true,
            },
            ServiceCommand::FetchRepositoryRemote {
                repo_path: "/repo".to_string(), remote_name: "origin".to_string(),
            },
            ServiceCommand::StageRepositoryPaths {
                repo_path: "/repo".to_string(), paths: vec!["src/main.rs".to_string()],
            },
            ServiceCommand::UnstageRepositoryPaths {
                repo_path: "/repo".to_string(), paths: vec!["src/main.rs".to_string()],
            },
            ServiceCommand::PreviewRepositoryCommit { repo_path: "/repo".to_string() },
            ServiceCommand::CreateRepositoryCommit {
                repo_path: "/repo".to_string(), message: "test".to_string(), expected_index_tree: "tree".to_string(),
            },
            ServiceCommand::DeleteRepositoryPath {
                repo_path: "/repo".to_string(), relative_path: "old.txt".to_string(),
            },
            ServiceCommand::PrepareAndPullRepositoryUpdate {
                repo_path: "/repo".to_string(), expected_branch: "main".to_string(),
                expected_local_oid: "local".to_string(), expected_remote_oid: "remote".to_string(),
                expected_status_token: "status".to_string(), mode: "stash".to_string(),
                stage_paths: vec![], commit_message: String::new(),
            },
            ServiceCommand::ListLocalRepositoryBranches { repo_path: "/repo".to_string() },
            ServiceCommand::SwitchRepositoryBranch {
                repo_path: "/repo".to_string(), branch_name: "feature/topic".to_string(),
            },
        ];
        let expected = [
            "save_conflict_resolution", "preview_repository_pull", "get_repository_changes",
            "read_repository_file_diff", "fetch_repository_remote", "stage_repository_paths",
            "unstage_repository_paths", "preview_repository_commit", "create_repository_commit",
            "delete_repository_path", "prepare_and_pull_repository_update",
            "list_local_repository_branches", "switch_repository_branch",
        ];
        for (command, action) in requests.into_iter().zip(expected) {
            let request = ServiceRequest {
                token: "authenticated-test-token".to_string(),
                command,
            };
            let encoded = serde_json::to_value(request).expect("encode service request");
            assert_eq!(encoded["token"], "authenticated-test-token");
            assert_eq!(encoded["command"]["action"], action);
            assert!(encoded["command"]["repo_path"].is_string());
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_overlapped_client_round_trips_with_service_listener() {
        use std::sync::mpsc;
        use std::thread;

        let pipe_name = format!(
            r"\\.\pipe\kastrick-gitmanager-test-{}",
            Uuid::new_v4().simple()
        );
        let server_pipe_name = pipe_name.clone();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);

        let server = thread::spawn(move || {
            let listener = bind_service_local_listener(&server_pipe_name)
                .expect("bind the production-style service pipe");
            ready_sender.send(()).expect("signal listener readiness");

            let accept_deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok(stream) => break stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < accept_deadline,
                            "timed out waiting for the overlapped client"
                        );
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("accept the overlapped client: {error}"),
                }
            };

            stream
                .set_nonblocking(true)
                .expect("use the production server's bounded pipe mode");
            let request = read_service_frame_with_timeout(
                &mut stream,
                Duration::from_secs(5),
            )
            .expect("read the framed client request");
            let request: serde_json::Value =
                serde_json::from_slice(&request).expect("decode the client request");
            assert_eq!(request["test"], true);

            let response = ServiceResponse {
                ok: true,
                status: ServiceStatus {
                    process_id: std::process::id(),
                    protocol_version: SERVICE_PROTOCOL_VERSION,
                    ..ServiceStatus::default()
                },
                error: None,
                data: None,
            };
            let response = serde_json::to_vec(&response).expect("encode service response");
            write_service_frame_with_timeout(
                &mut stream,
                &response,
                Duration::from_secs(5),
            )
            .expect("write the framed service response");
        });

        ready_receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("wait for service pipe listener");

        let (response, server_pid) = send_windows_service_frame(
            &pipe_name,
            br#"{"test":true}"#,
            Duration::from_secs(2),
            Duration::from_secs(5),
            false,
        )
        .expect("round-trip through the overlapped named-pipe client");
        assert_eq!(server_pid, std::process::id());

        let response: ServiceResponse =
            serde_json::from_slice(&response).expect("decode service response");
        assert!(response.ok);
        assert_eq!(response.status.process_id, server_pid);
        server.join().expect("join service listener thread");
    }

    #[test]
    fn named_pipe_peer_pid_must_match_authenticated_service_status() {
        assert!(super::service_pipe_server_identity_matches(4321, 4321));
        assert!(!super::service_pipe_server_identity_matches(0, 4321));
        assert!(!super::service_pipe_server_identity_matches(4321, 0));
        assert!(!super::service_pipe_server_identity_matches(4321, 9876));
    }

    #[test]
    fn remote_check_request_uses_the_authenticated_control_protocol() {
        let request = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::RequestRemoteCheck,
        };
        let encoded = serde_json::to_value(request).expect("encode remote check request");
        assert_eq!(encoded["token"], "test-token");
        assert_eq!(encoded["command"]["action"], "request_remote_check");
    }

    #[test]
    fn repository_scan_request_uses_the_authenticated_control_protocol() {
        let request = ServiceRequest {
            token: "test-token".to_string(),
            command: ServiceCommand::RequestScan,
        };
        let encoded = serde_json::to_value(request).expect("encode scan request");
        assert_eq!(encoded["token"], "test-token");
        assert_eq!(encoded["command"]["action"], "request_scan");
    }

    #[test]
    fn gpu_compatibility_switch_is_consumed_without_losing_other_arguments() {
        let mut arguments = vec![
            std::ffi::OsString::from("--setup"),
            std::ffi::OsString::from("--disable-webview-gpu"),
            std::ffi::OsString::from("--profile"),
            std::ffi::OsString::from("test"),
        ];

        assert!(super::take_disable_webview_gpu_flag(&mut arguments));
        assert_eq!(
            arguments,
            vec![
                std::ffi::OsString::from("--setup"),
                std::ffi::OsString::from("--profile"),
                std::ffi::OsString::from("test"),
            ]
        );
        assert!(!super::take_disable_webview_gpu_flag(&mut arguments));
    }

    #[test]
    fn suspension_window_is_bounded() {
        assert_eq!(DEFAULT_SUSPENSION_SECONDS, 120);
        assert!(MIN_SUSPENSION_SECONDS >= 10);
        assert!(MAX_SUSPENSION_SECONDS <= 600);
        assert!(DEFAULT_SUSPENSION_SECONDS <= MAX_SUSPENSION_SECONDS);
    }

    #[test]
    fn service_suspension_can_be_resumed_and_expires() {
        let path = std::env::temp_dir()
            .join(format!("gitmanager-crash-helper-{}.json", Uuid::new_v4()));
        let state = ServiceState::load(path.clone());
        assert!(!state.is_suspended());

        let status = state.suspend(0);
        assert!(status.suspended);
        assert!(status.remaining_seconds <= MIN_SUSPENSION_SECONDS);
        assert!(status.remaining_seconds > 0);

        assert!(!state.resume().suspended);

        *state.suspended_until.lock().unwrap() =
            Some(SystemTime::now() - Duration::from_secs(1));
        assert!(!state.is_suspended());
    }

    #[test]
    fn suspension_deadline_survives_a_service_restart() {
        let path = std::env::temp_dir()
            .join(format!("gitmanager-crash-helper-{}.json", Uuid::new_v4()));

        let first_process = ServiceState::load(path.clone());
        let suspended = first_process.suspend(60);
        assert!(suspended.suspended);
        drop(first_process);

        let restarted_process = ServiceState::load(path.clone());
        let recovered_status = restarted_process.status("recovered");
        assert!(recovered_status.suspended);
        assert!(recovered_status.remaining_seconds > 0);
        assert!(recovered_status.remaining_seconds <= 60);

        assert!(!restarted_process.resume().suspended);
        assert!(!ServiceState::load(path.clone()).is_suspended());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn running_service_observes_a_queued_external_suspend_and_resume() {
        let path = std::env::temp_dir()
            .join(format!("gitmanager-crash-helper-{}.json", Uuid::new_v4()));
        let service = ServiceState::load(path.clone());
        assert!(!service.is_suspended());

        let deadline = SystemTime::now() + Duration::from_secs(45);
        let queued = SuspensionRecord {
            suspended_until_unix_ms: Some(super::deadline_to_unix_ms(deadline).unwrap()),
        };
        super::write_private_json(&path, &queued).unwrap();
        assert!(service.is_suspended());

        let active = SuspensionRecord { suspended_until_unix_ms: None };
        super::write_private_json(&path, &active).unwrap();
        assert!(!service.is_suspended());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn suspension_requests_are_clamped_to_the_maximum() {
        let path = std::env::temp_dir()
            .join(format!("gitmanager-crash-helper-{}.json", Uuid::new_v4()));
        let state = ServiceState::load(path.clone());
        let status = state.suspend(u64::MAX);
        assert!(status.suspended);
        assert!(status.remaining_seconds <= MAX_SUSPENSION_SECONDS);
        assert!(status.remaining_seconds >= MAX_SUSPENSION_SECONDS - 1);
    }
}
