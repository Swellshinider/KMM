//! `kmm session`: an elevated helper, approved once through UAC, that runs `kmm` commands for
//! whoever holds its id. Each request runs as a child `kmm` process, so every command behaves
//! as it does outside a session.
//!
//! The id is `<tag>.<helper pid>.<secret>`. Only the tag is part of the pipe name (pipe names can
//! be listed); the helper generates the secret and hands it to the process that started it, so it
//! is never on the helper's command line. The pid lets a client refuse a pipe that another
//! process created under the same name after the session ended.

use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    ptr,
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_CANCELLED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS,
        TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_READ, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    },
    System::{
        Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent, SetConsoleTitleW},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
            PeekNamedPipe,
        },
        Threading::{
            CREATE_NEW_PROCESS_GROUP, GetCurrentProcess, GetProcessId, INFINITE, OpenProcess,
            OpenProcessToken, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        },
    },
    UI::{
        Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWMINNOACTIVE,
    },
};

use crate::{
    cancel::{CancelFlag, sleep_cancellable},
    cli::{Cli, Command as KmmCommand, SessionCommand},
    native::HotkeyGuard,
};

const ID_ENV: &str = "KMM_SESSION";
/// Set on the children of a session to the helper's pid: they run locally, leave the emergency
/// stop to the helper, and cancel if it dies.
const CHILD_ENV: &str = "KMM_SESSION_CHILD";
const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(30);
/// A client sends its request as soon as it connects; a silent one must not block the others.
const REQUEST_LIMIT: Duration = Duration::from_secs(5);
/// How long a reply may take to be picked up before the client is dropped.
const REPLY_LIMIT: Duration = Duration::from_secs(2);
const MAX_FRAME: u32 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Request {
    secret: String,
    stop: bool,
    args: Vec<String>,
    cwd: String,
    env: Vec<(String, String)>,
    stdin: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Response {
    code: u8,
    stdout: String,
    stderr: String,
}

impl Response {
    fn error(message: &str) -> Self {
        Self {
            code: 1,
            stdout: String::new(),
            stderr: format!("ERR: {message}\n"),
        }
    }
}

pub(crate) fn in_session() -> bool {
    env::var_os(CHILD_ENV).is_some()
}

/// In a session child, cancels when the helper dies: nobody else could interrupt the command then.
pub(crate) fn watch_helper(cancel: &CancelFlag) {
    let Some(pid) = env::var(CHILD_ENV).ok().and_then(|pid| pid.parse().ok()) else {
        return;
    };
    // SAFETY: only asks to wait for the process; the handle lives as long as this process.
    let helper = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if helper.is_null() {
        cancel.cancel();
        return;
    }
    let (helper, cancel) = (helper as usize, cancel.clone());
    thread::spawn(move || {
        // SAFETY: the handle opened above is never closed.
        unsafe { WaitForSingleObject(helper as HANDLE, INFINITE) };
        cancel.cancel();
    });
}

/// `<tag>.<helper pid>.<secret>`.
fn parse_id(id: &str) -> Option<(&str, u32, &str)> {
    let (tag, rest) = id.split_once('.')?;
    let (pid, secret) = rest.split_once('.')?;
    let pid = pid.parse().ok()?;
    is_tag(tag).then_some((tag, pid, secret))
}

/// Sends the command to the session named by `--session` or `KMM_SESSION` and returns its exit
/// code; `None` means the command runs in this process.
pub(crate) fn forward(cli: &Cli, cancel: &CancelFlag) -> Result<Option<u8>, String> {
    let session_command = matches!(cli.command, KmmCommand::Session { .. });
    if in_session() {
        return match session_command {
            true => Err("'session' commands cannot run inside a session".into()),
            false => Ok(None),
        };
    }
    // An empty flag is usually an unset shell variable; running locally would not be expected.
    if cli.session.as_deref() == Some("") {
        return Err("--session needs an id (is the variable you passed empty?)".into());
    }
    let env_id = || env::var(ID_ENV).ok().filter(|id| !id.is_empty());
    let Some(id) = cli.session.clone().or_else(env_id) else {
        return Ok(None);
    };
    let stop = matches!(
        cli.command,
        KmmCommand::Session {
            action: SessionCommand::Stop
        }
    );
    if session_command && !stop {
        return Ok(None);
    }
    let (tag, helper, secret) =
        parse_id(&id).ok_or("Invalid session id; copy the one 'kmm session start' printed")?;
    let stdin = match &cli.command {
        KmmCommand::Run { file, .. } if file == "-" => {
            Some(crate::read_automation_input(file, cancel)?)
        }
        _ => None,
    };
    let args = env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "Arguments must be valid Unicode")?;
    let cwd = env::current_dir()
        .map_err(|e| format!("Cannot read the current directory: {e}"))?
        .to_string_lossy()
        .into_owned();
    let env = env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(key, _)| is_forwarded_env(key))
        .collect();
    let request = Request {
        secret: secret.into(),
        stop,
        args: strip_session_args(args),
        cwd,
        env,
        stdin,
    };
    let response = exchange(tag, helper, request, cancel)?;
    print!("{}", response.stdout);
    eprint!("{}", response.stderr);
    Ok(Some(response.code))
}

/// Starts a helper, elevated unless `elevate` is false (tests), and returns its id.
pub(crate) fn start(elevate: bool, cancel: &CancelFlag) -> Result<String, String> {
    let tag = random_hex(8)?;
    let sid = current_user_sid()?;
    let helper = Helper::launch(
        elevate,
        &format!("session serve {tag} {} {sid}", std::process::id()),
    )?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut pipe = loop {
        match open_pipe(&tag) {
            Ok(pipe) => break pipe,
            Err(_) if helper.has_exited() => {
                return Err("The session helper exited while starting".into());
            }
            Err(error) if Instant::now() >= deadline => {
                return Err(format!("Cannot reach the session helper: {error}"));
            }
            Err(_) => sleep_cancellable(Duration::from_millis(30), cancel)?,
        }
    };
    if !served_by(&pipe, helper.id()) {
        return Err("Another process owns the session pipe; no session was started".into());
    }
    let secret: String =
        read_frame(&mut pipe).map_err(|e| format!("Session handshake failed: {e}"))?;
    Ok(format!("{tag}.{}.{secret}", helper.id()))
}

fn served_by(pipe: &File, pid: u32) -> bool {
    let mut server = 0;
    // SAFETY: a live pipe handle and a valid output pointer.
    let known = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) };
    known != 0 && server == pid
}

/// Body of the hidden `session serve` command, run in the helper's own console.
pub(crate) fn serve(
    tag: &str,
    client_pid: u32,
    sid: &str,
    cancel: &CancelFlag,
) -> Result<(), String> {
    // Every request runs this file with administrator rights. Keep it open without write or
    // delete sharing, so it cannot be replaced or renamed away while the session lasts.
    let exe = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| format!("Cannot locate kmm: {e}"))?;
    let _exe_lock = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&exe)
        .map_err(|e| format!("Cannot lock the kmm executable: {e}"))?;
    let pipe = create_pipe(tag, sid)?;
    let secret = random_hex(16)?;
    // SAFETY: NUL-terminated title.
    unsafe { SetConsoleTitleW(wide("kmm session").as_ptr()) };
    // Held for the whole session: idle, Ctrl+Alt+F9 ends it; busy, it also stops the command.
    let _hotkey = HotkeyGuard::start(cancel.clone())?;
    println!(
        "kmm session is running.\nClose this window or press Ctrl+Alt+F9 to end it (it ends by itself after 30 idle minutes)."
    );
    // (last activity, allowed idle time), locked for as long as a request is handled.
    let activity = Arc::new(Mutex::new((Instant::now(), HANDSHAKE_LIMIT)));
    let worker = {
        let (activity, cancel) = (activity.clone(), cancel.clone());
        thread::spawn(move || accept_loop(pipe, client_pid, &secret, &exe, &activity, &cancel))
    };
    loop {
        thread::sleep(Duration::from_millis(50));
        if let Ok(guard) = activity.try_lock() {
            let (last, limit) = *guard;
            if cancel.is_cancelled() || last.elapsed() >= limit {
                // Never released, so no further request can start a command while exiting.
                std::mem::forget(guard);
                return Ok(());
            }
        }
        if worker.is_finished() {
            return Err("The session pipe failed".into());
        }
    }
}

fn accept_loop(
    pipe: File,
    client_pid: u32,
    secret: &str,
    exe: &Path,
    activity: &Mutex<(Instant, Duration)>,
    cancel: &CancelFlag,
) {
    let mut started = false;
    let lock = || activity.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        // SAFETY: a live synchronous pipe handle; blocks until a client connects.
        let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), ptr::null_mut()) };
        // SAFETY: reads the error of the call above.
        if connected == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
            // A client that left before the connection was accepted.
            // SAFETY: same handle.
            if unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) } == 0 {
                return;
            }
            continue;
        }
        if !started {
            let mut client = 0;
            // SAFETY: connected pipe and a valid output pointer.
            let known = unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut client) };
            if known != 0 && client == client_pid {
                reply(&pipe, &secret);
                started = true;
                *lock() = (Instant::now(), IDLE_LIMIT);
            }
        } else if let Ok(request) = read_frame::<Request>(&mut Timed::new(&pipe, REQUEST_LIMIT)) {
            // Checked before the lock: a caller without the secret must not be able to hold
            // off the emergency stop or the idle limit.
            if request.secret != secret {
                reply(&pipe, &Response::error("Unknown session id"));
            } else {
                let mut activity = lock();
                let response = if request.stop {
                    // Before the reply, so a queued request cannot start afterwards.
                    cancel.cancel();
                    Response {
                        code: 0,
                        stdout: "OK session stopped\n".into(),
                        stderr: String::new(),
                    }
                } else {
                    run_child(&request, exe, &pipe, cancel).unwrap_or_else(|e| Response::error(&e))
                };
                reply(&pipe, &response);
                *activity = (Instant::now(), IDLE_LIMIT);
            }
        }
        // SAFETY: same handle; readies it for the next client.
        unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
    }
}

/// Writes a small reply and waits briefly for the client to take it and leave. Not
/// `FlushFileBuffers`, which would wait forever for a client that never reads.
fn reply(mut pipe: &File, value: &impl Serialize) {
    if write_frame(&mut pipe, value).is_err() {
        return; // The client is gone; there is nobody left to tell.
    }
    let deadline = Instant::now() + REPLY_LIMIT;
    while !client_gone(pipe) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
}

/// Reads from a connected pipe until a deadline, so a silent client cannot hold the helper.
struct Timed<'a> {
    pipe: &'a File,
    deadline: Instant,
}

impl<'a> Timed<'a> {
    fn new(pipe: &'a File, limit: Duration) -> Self {
        Self {
            pipe,
            deadline: Instant::now() + limit,
        }
    }
}

impl Read for Timed<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let ready = available(self.pipe)? as usize;
            if ready > 0 {
                let length = buffer.len().min(ready);
                return self.pipe.read(&mut buffer[..length]);
            }
            if Instant::now() >= self.deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Runs one command in a child `kmm`. A client that goes away, or the emergency stop, is passed
/// on as `Ctrl+Break`, which makes the child release its keys and buttons; it is never killed.
fn run_child(
    request: &Request,
    exe: &Path,
    pipe: &File,
    cancel: &CancelFlag,
) -> Result<Response, String> {
    let mut command = Command::new(exe);
    command
        .args(&request.args)
        .current_dir(&request.cwd)
        .env_remove(ID_ENV);
    // Only the caller's KMM_* settings apply.
    for (key, _) in env::vars_os() {
        if key.to_str().is_some_and(is_forwarded_env) {
            command.env_remove(key);
        }
    }
    command
        .envs(
            request
                .env
                .iter()
                .filter(|(key, _)| is_forwarded_env(key))
                .map(|(key, value)| (key, value)),
        )
        .env(CHILD_ENV, std::process::id().to_string())
        .stdin(if request.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Shares this console, so Ctrl+Break can reach it and nothing else.
        .creation_flags(CREATE_NEW_PROCESS_GROUP);
    // A stop, or a client that left, since the request arrived: send no input at all.
    if cancel.is_cancelled() || client_gone(pipe) {
        return Ok(Response {
            code: 130,
            stdout: String::new(),
            stderr: "ERR: The session has ended\n".into(),
        });
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot run the command: {e}"))?;
    if let (Some(mut input), Some(text)) = (child.stdin.take(), request.stdin.clone()) {
        thread::spawn(move || input.write_all(text.as_bytes()));
    }
    let drain = |stream: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut stream) = stream {
                let _ = stream.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let stdout = drain(child.stdout.take().map(|s| Box::new(s) as _));
    let stderr = drain(child.stderr.take().map(|s| Box::new(s) as _));

    let mut signalled: Option<Instant> = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        // Repeated in case the child had not installed its handler yet; cancelling is idempotent.
        let due = signalled.is_none_or(|at| at.elapsed() >= Duration::from_millis(200));
        if due && (cancel.is_cancelled() || client_gone(pipe)) {
            // SAFETY: the child leads its own process group on this console.
            unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) };
            signalled = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(10));
    };
    let code = match status.code() {
        Some(0) => 0,
        _ if signalled.is_some() => 130,
        code => code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1),
    };
    let mut response = Response {
        code,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    };
    if cancel.is_cancelled() {
        response.code = 130;
        response.stderr.push_str("ERR: The session has ended\n");
    }
    Ok(response)
}

/// Bytes waiting to be read; an error once the other end has left.
fn available(pipe: &File) -> io::Result<u32> {
    let mut waiting = 0;
    // SAFETY: a peek with no buffer only writes the byte count.
    let peeked = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut waiting,
            ptr::null_mut(),
        )
    };
    if peeked == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(waiting)
}

fn client_gone(pipe: &File) -> bool {
    available(pipe).is_err()
}

/// Removes `--session <id>` / `--session=<id>`; everything after `--` is literal text.
fn strip_session_args(args: Vec<String>) -> Vec<String> {
    let mut kept = Vec::with_capacity(args.len());
    let mut args = args.into_iter();
    let mut literal = false;
    while let Some(arg) = args.next() {
        if !literal && arg == "--session" {
            args.next();
            continue;
        }
        if !literal && arg.starts_with("--session=") {
            continue;
        }
        literal |= arg == "--";
        kept.push(arg);
    }
    kept
}

fn is_forwarded_env(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    key.starts_with("KMM_") && key != ID_ENV && key != CHILD_ENV
}

fn is_tag(tag: &str) -> bool {
    !tag.is_empty() && tag.len() <= 32 && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

fn pipe_name(tag: &str) -> String {
    format!(r"\\.\pipe\kmm-{tag}")
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn open_pipe(tag: &str) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        // A server we do not know must not be able to act as this process.
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(pipe_name(tag))
}

/// Single-instance local pipe that only `sid` may open, including from a non-elevated process.
fn create_pipe(tag: &str, sid: &str) -> Result<File, String> {
    let valid_sid =
        sid.starts_with("S-1-") && sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !is_tag(tag) || !valid_sid {
        return Err("Invalid session arguments".into());
    }
    let sddl = wide(&format!("D:P(A;;GRGW;;;{sid})S:(ML;;NWNR;;;ME)"));
    let mut descriptor = ptr::null_mut();
    // SAFETY: NUL-terminated SDDL; the descriptor is freed below.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(format!(
            "Cannot build the session pipe permissions: {}",
            io::Error::last_os_error()
        ));
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: NUL-terminated name; `attributes` and its descriptor outlive the call.
    let handle = unsafe {
        CreateNamedPipeW(
            wide(&pipe_name(tag)).as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            &attributes,
        )
    };
    let error = io::Error::last_os_error();
    // SAFETY: allocated by the conversion above and no longer referenced.
    unsafe { LocalFree(descriptor) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(format!("Cannot create the session pipe: {error}"));
    }
    // SAFETY: a freshly created handle that the File now owns.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn exchange(
    tag: &str,
    helper: u32,
    request: Request,
    cancel: &CancelFlag,
) -> Result<Response, String> {
    const ENDED: &str = "No kmm session with this id (it may have ended); run 'kmm session start'";
    let mut pipe = loop {
        match open_pipe(tag) {
            Ok(pipe) => break pipe,
            // Another command is running.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                sleep_cancellable(Duration::from_millis(30), cancel)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ENDED.into()),
            Err(e) => return Err(format!("Cannot open the kmm session: {e}")),
        }
    };
    // The name of an ended session may have been taken over: send nothing to a stranger.
    if !served_by(&pipe, helper) {
        return Err(ENDED.into());
    }
    // On a helper thread so Ctrl+C can abandon the wait; exiting closes the pipe, which tells
    // the helper to stop the command.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let reply = write_frame(&mut pipe, &request).and_then(|()| read_frame(&mut pipe));
        let _ = tx.send(reply);
    });
    loop {
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(reply) => return reply.map_err(|e| format!("The kmm session did not answer: {e}")),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("The kmm session request stopped unexpectedly".into());
            }
        }
    }
}

fn write_frame(pipe: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    let length = u32::try_from(bytes.len())
        .ok()
        .filter(|length| *length <= MAX_FRAME)
        .ok_or_else(|| io::Error::other("message too large"))?;
    pipe.write_all(&length.to_le_bytes())?;
    pipe.write_all(&bytes)
}

fn read_frame<T: DeserializeOwned>(pipe: &mut impl Read) -> io::Result<T> {
    let mut length = [0; 4];
    pipe.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length);
    if length > MAX_FRAME {
        return Err(io::Error::other("message too large"));
    }
    let mut bytes = vec![0; length as usize];
    pipe.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// `bytes` bytes from the system's cryptographic generator, in hex.
fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buffer = vec![0u8; bytes];
    // SAFETY: the buffer is writable for the length passed.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(format!("Cannot generate a session id (status {status:#x})"));
    }
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// One token attribute of this process; `u64` storage keeps the structures aligned.
fn token_information(class: TOKEN_INFORMATION_CLASS) -> Result<Vec<u64>, String> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the pseudo handle is always valid; `token` is closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err("Cannot open the process token".into());
    }
    let mut buffer = vec![0u64; 64];
    let mut needed = 0;
    // SAFETY: the buffer is writable for the length passed.
    let read = unsafe {
        let read = GetTokenInformation(
            token,
            class,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * size_of::<u64>()) as u32,
            &mut needed,
        );
        CloseHandle(token);
        read
    };
    if read == 0 {
        return Err("Cannot read the process token".into());
    }
    Ok(buffer)
}

pub(crate) fn is_elevated() -> bool {
    token_information(TokenElevation).is_ok_and(|info| {
        // SAFETY: the buffer holds the TOKEN_ELEVATION the query wrote.
        unsafe { (*info.as_ptr().cast::<TOKEN_ELEVATION>()).TokenIsElevated != 0 }
    })
}

fn current_user_sid() -> Result<String, String> {
    let info = token_information(TokenUser)?;
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: the buffer holds a TOKEN_USER whose SID points into it; `text` is freed below.
    unsafe {
        let user = &*info.as_ptr().cast::<TOKEN_USER>();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err("Cannot read the current user".into());
        }
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(sid)
    }
}

struct Helper(HANDLE);

impl Helper {
    /// Runs `kmm <parameters>` in a minimized window, asking for elevation through UAC.
    fn launch(elevate: bool, parameters: &str) -> Result<Self, String> {
        let exe = env::current_exe().map_err(|e| format!("Cannot locate kmm: {e}"))?;
        let exe = wide(&exe.to_string_lossy());
        let verb = wide(if elevate { "runas" } else { "open" });
        let parameters = wide(parameters);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: verb.as_ptr(),
            lpFile: exe.as_ptr(),
            lpParameters: parameters.as_ptr(),
            nShow: SW_SHOWMINNOACTIVE,
            ..Default::default()
        };
        // SAFETY: every string is NUL-terminated and outlives this synchronous call.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            // SAFETY: reads the error of the call above.
            return Err(if unsafe { GetLastError() } == ERROR_CANCELLED {
                "Administrator approval was declined; no session was started".into()
            } else {
                format!(
                    "Cannot start the session helper: {}",
                    io::Error::last_os_error()
                )
            });
        }
        if info.hProcess.is_null() {
            return Err("Cannot start the session helper".into());
        }
        Ok(Self(info.hProcess))
    }

    fn id(&self) -> u32 {
        // SAFETY: the owned process handle is live.
        unsafe { GetProcessId(self.0) }
    }

    fn has_exited(&self) -> bool {
        // SAFETY: the owned process handle is live; a zero timeout only polls.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // SAFETY: closes the handle once; the helper keeps running.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_arguments_are_removed_only_before_the_separator() {
        let strip = |args: &[&str]| {
            strip_session_args(args.iter().map(|a| a.to_string()).collect()).join(" ")
        };
        assert_eq!(strip(&["--session", "ab.cd", "click", "1,2"]), "click 1,2");
        assert_eq!(
            strip(&["click", "--session=ab.cd", "--right"]),
            "click --right"
        );
        assert_eq!(
            strip(&["type", "--session=x", "--", "--session", "foo"]),
            "type -- --session foo"
        );
        assert_eq!(strip(&["apps", "--session"]), "apps");
    }

    #[test]
    fn session_ids_have_a_tag_a_pid_and_a_secret() {
        assert_eq!(parse_id("1a2b.42.ffee"), Some(("1a2b", 42, "ffee")));
        for bad in ["1a2b.ffee", "1a2b.x.ffee", "..\\x.1.ff", ".1.ff", "1a2b"] {
            assert_eq!(parse_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_kmm_settings_are_forwarded() {
        assert!(is_forwarded_env("KMM_SCREENSHOT_DIR"));
        assert!(is_forwarded_env("kmm_config_path"));
        assert!(!is_forwarded_env("KMM_SESSION"));
        assert!(!is_forwarded_env("Kmm_Session_Child"));
        assert!(!is_forwarded_env("PATH"));
    }

    #[test]
    fn frames_round_trip_and_reject_oversized_lengths() {
        let mut wire = Vec::new();
        write_frame(&mut wire, &"hello").unwrap();
        assert_eq!(read_frame::<String>(&mut wire.as_slice()).unwrap(), "hello");
        let huge = (MAX_FRAME + 1).to_le_bytes();
        assert!(read_frame::<String>(&mut huge.as_slice()).is_err());
    }
}
