use std::{collections::BTreeMap, fs::{File, OpenOptions}, io::{Read, Seek, SeekFrom, Write}, path::PathBuf, process::{Child, Command, Stdio}, thread, time::{Duration, Instant}};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use super::package::{self, Manifest, Package};

const LIMIT: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    package: PathBuf,
    hash: String,
    granted_capabilities: Vec<String>,
    action: String,
    params: BTreeMap<String, String>,
    data_dir: PathBuf,
    response_file: PathBuf,
    gate_file: PathBuf,
}

#[derive(Serialize)]
struct Invocation<'a> {
    action: &'a str,
    params: &'a BTreeMap<String, String>,
    data_dir: &'a std::path::Path,
    granted_capabilities: &'a [String],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Response {
    pub ok: bool,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub error: String,
}

#[repr(C)]
struct Buffer {
    pointer: *mut u8,
    length: usize,
}

type Free = unsafe extern "C" fn(*mut u8, usize);

// The ABI necessarily trusts plugin pointers. All such memory access is confined
// to the worker: malformed pointers terminate only that process, never the GUI.
unsafe fn consume(buffer: Buffer, free: Free) -> Result<Vec<u8>> {
    ensure!(buffer.length <= LIMIT, "Plugin returned an oversized ABI buffer");
    ensure!(buffer.length == 0 || !buffer.pointer.is_null(), "Plugin returned a null ABI buffer");
    let bytes = if buffer.length == 0 { Vec::new() } else {
        unsafe { std::slice::from_raw_parts(buffer.pointer, buffer.length) }.to_vec()
    };
    unsafe { free(buffer.pointer, buffer.length) };
    Ok(bytes)
}

pub(super) fn main(args: &[String]) -> Result<()> {
    ensure!(args.len() == 2 && args[1] == "--plugin-worker", "Plugin workers accept only --plugin-worker and a bounded stdin request");
    let mut bytes = Vec::new();
    std::io::stdin().take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "Plugin worker request is too large");
    let request: Request = serde_json::from_slice(&bytes).context("Invalid plugin worker request")?;
    // The host opens this gate only after Windows job assignment. Without this
    // handshake a fast worker could spawn plugin descendants before containment.
    let start = Instant::now();
    while !request.gate_file.try_exists()? {
        ensure!(start.elapsed() < TIMEOUT, "Plugin worker launch gate timed out");
        thread::sleep(Duration::from_millis(5));
    }
    ensure!(package::reject_link(&request.gate_file)?.is_file(), "Invalid plugin worker launch gate");
    let package = package::inspect(&request.package)?;
    ensure!(package.info.sha256 == request.hash && package.info.capabilities == request.granted_capabilities, "Worker package hash or capabilities differ from consent");
    ensure!(package.info.actions.contains(&request.action), "Worker action is not declared by the plugin");
    ensure!(package::reject_link(&request.data_dir)?.is_dir(), "Plugin data directory is invalid");
    ensure!(package::reject_link(&request.response_file)?.is_file(), "Plugin response destination is invalid");
    let input = serde_json::to_vec(&Invocation {
        action: &request.action, params: &request.params, data_dir: &request.data_dir,
        granted_capabilities: &request.granted_capabilities,
    })?;
    ensure!(input.len() <= LIMIT, "Plugin action request is too large");
    let response = unsafe { invoke(&package, &input)? };
    let bytes = serde_json::to_vec(&response)?;
    ensure!(bytes.len() <= LIMIT, "Plugin response is too large");
    let mut destination = OpenOptions::new().write(true).truncate(true).open(&request.response_file)?;
    destination.write_all(&bytes)?;
    destination.sync_all()?;
    Ok(())
}

unsafe fn invoke(package: &Package, input: &[u8]) -> Result<Response> {
    #[cfg(windows)]
    let library: libloading::Library = unsafe {
        // Search package-local dependencies and trusted Windows system locations,
        // not the application's working directory or an inherited PATH.
        libloading::os::windows::Library::load_with_flags(&package.library, 0x100 | 0x1000)?
    }.into();
    #[cfg(not(windows))]
    let library = unsafe { libloading::Library::new(&package.library) }.context("Loading native plugin library in worker")?;
    let abi = unsafe { library.get::<unsafe extern "C" fn() -> u32>(b"starpie_plugin_abi_version_v1\0") }?;
    let describe = unsafe { library.get::<unsafe extern "C" fn() -> Buffer>(b"starpie_plugin_describe_v1\0") }?;
    let execute = unsafe { library.get::<unsafe extern "C" fn(*const u8, usize) -> Buffer>(b"starpie_plugin_execute_v1\0") }?;
    let free = unsafe { library.get::<Free>(b"starpie_plugin_free_v1\0") }?;
    ensure!(unsafe { abi() } == super::ABI_VERSION, "Plugin export has an incompatible ABI version");
    let descriptor = unsafe { consume(describe(), *free) }?;
    let descriptor: Manifest = serde_json::from_slice(&descriptor).context("Invalid native plugin descriptor")?;
    ensure!(descriptor == package.manifest, "Plugin runtime descriptor does not match the inspected manifest (including capabilities and actions)");
    let bytes = unsafe { consume(execute(input.as_ptr(), input.len()), *free) }?;
    let response: Response = serde_json::from_slice(&bytes).context("Invalid native plugin action response")?;
    ensure!((response.ok && response.error.is_empty()) || (!response.ok && !response.error.is_empty()), "Plugin returned an inconsistent action result");
    Ok(response)
}

struct Worker {
    child: Child,
    #[cfg(windows)]
    job: windows::Win32::Foundation::HANDLE,
}

impl Drop for Worker {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL); }
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(windows)]
        unsafe { let _ = windows::Win32::Foundation::CloseHandle(self.job); }
    }
}

#[cfg(windows)]
fn attach_job(child: &Child) -> Result<windows::Win32::Foundation::HANDLE> {
    use std::{mem::size_of, os::windows::io::AsRawHandle};
    use windows::Win32::{Foundation::{CloseHandle, HANDLE}, System::JobObjects::{CreateJobObjectW, SetInformationJobObject, AssignProcessToJobObject, JobObjectExtendedLimitInformation, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE}};
    unsafe {
        let job = CreateJobObjectW(None, None)?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Err(error) = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits as *const _ as *const _, size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32)
            .and_then(|()| AssignProcessToJobObject(job, HANDLE(child.as_raw_handle()))) {
            let _ = CloseHandle(job);
            return Err(error.into());
        }
        Ok(job)
    }
}

pub(super) fn execute(package: &Package, action: &str, params: &BTreeMap<String, String>, data_dir: PathBuf) -> Result<Response> {
    let directory = tempfile::Builder::new().prefix("starpie-worker-").tempdir()?;
    let response_file = directory.path().join("response.json");
    let gate_file = directory.path().join("launch.ready");
    let response = File::create(&response_file)?;
    drop(response);
    let request = serde_json::to_vec(&Request {
        package: package.info.path.clone(), hash: package.info.sha256.clone(),
        granted_capabilities: package.info.capabilities.clone(), action: action.into(), params: params.clone(),
        data_dir, response_file: response_file.clone(),
        gate_file: gate_file.clone(),
    })?;
    ensure!(request.len() <= LIMIT, "Plugin worker request is too large");
    let mut input = tempfile::tempfile_in(directory.path())?;
    input.write_all(&request)?;
    input.seek(SeekFrom::Start(0))?;
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("--plugin-worker").current_dir(&package.info.path)
        .stdin(Stdio::from(input)).stdout(Stdio::null()).stderr(Stdio::null()).env_clear();
    for variable in ["SystemRoot", "WINDIR", "TEMP", "TMP", "HOME", "USERPROFILE", "LANG"] {
        if let Some(value) = std::env::var_os(variable) { command.env(variable, value); }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setpgid(0, 0) != 0 { return Err(std::io::Error::last_os_error()); }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let child = command.spawn().context("Starting isolated plugin worker")?;
    #[cfg(windows)]
    let job = match attach_job(&child) {
        Ok(job) => job,
        Err(error) => {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.context("Assigning plugin worker to its cleanup job"));
        }
    };
    let mut worker = Worker { child, #[cfg(windows)] job };
    File::create(gate_file)?.sync_all()?;
    let start = Instant::now();
    loop {
        if let Some(status) = worker.child.try_wait()? {
            ensure!(status.success(), "Native plugin worker exited abnormally ({status}); plugin code did not execute in the host process");
            break;
        }
        ensure!(start.elapsed() < TIMEOUT, "Native plugin worker timed out after {} seconds", TIMEOUT.as_secs());
        thread::sleep(Duration::from_millis(10));
    }
    // Drop kills any descendants before reading the private result file.
    drop(worker);
    ensure!(package::reject_link(&response_file)?.len() <= LIMIT as u64, "Plugin worker response is too large");
    let mut bytes = Vec::new();
    File::open(&response_file)?.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "Plugin worker response is too large");
    serde_json::from_slice(&bytes).context("Plugin worker produced no valid result")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_rejects_entrypoint_arguments() {
        assert!(main(&["starpie".into(), "--plugin-worker".into(), "arbitrary-symbol".into()]).is_err());
        assert!(main(&["starpie".into()]).is_err());
    }

    #[test]
    fn plugin_results_require_typed_status() {
        assert!(serde_json::from_slice::<Response>(br#"{"output":"not a status"}"#).is_err());
        assert!(serde_json::from_slice::<Response>(br#"{"ok":true,"unexpected":42}"#).is_err());
    }
}
