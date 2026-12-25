#[cfg(not(target_os = "macos"))]
#[path = "../src/process/macos.rs"]
mod macos;

#[cfg(target_os = "macos")]
mod native {
    use std::{
        io::{self, Read},
        os::unix::process::CommandExt,
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };
    use tui_frame::process::{group_exited, list, read};

    struct OwnedGroup(Option<Child>);
    impl OwnedGroup {
        fn pid(&self) -> i32 {
            self.0.as_ref().unwrap().id() as i32
        }
        fn reap(&mut self) {
            self.0.as_mut().unwrap().wait().unwrap();
            self.0.take();
        }
    }
    impl Drop for OwnedGroup {
        fn drop(&mut self) {
            if let Some(child) = &mut self.0 {
                // The unreaped leader pins its PID until cleanup completes.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.wait();
            }
        }
    }
    fn group(script: &str) -> OwnedGroup {
        OwnedGroup(Some(
            Command::new("/bin/sh")
                .args(["-c", script])
                .process_group(0)
                .spawn()
                .unwrap(),
        ))
    }
    fn await_zombie(pid: i32) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &raw mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            assert_eq!(result, 0, "waitid: {}", io::Error::last_os_error());
            if unsafe { info.si_pid() } == pid {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("owned process did not become a zombie");
    }
    #[test]
    #[ignore = "native subprocess entrypoint exercised by the process identity test"]
    fn process_identity_fixture() {
        let _ = io::stdin().read(&mut [0]);
    }

    #[test]
    fn reads_native_identity_directory_resources_and_preserves_empty_first_argument() {
        // The OS can redact the environment of a protected system executable.
        let executable = std::env::current_exe().unwrap();
        let args = ["--ignored", "--exact", "native::process_identity_fixture"];
        let child = Command::new(&executable)
            .args(args)
            .arg0("")
            .env_clear()
            .env("FRAME_A", "one")
            .env("FRAME_B", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let child = OwnedGroup(Some(child));
        let pid = child.pid();
        let sample = read(pid);
        assert_eq!(sample.parent_pid.value, Some(std::process::id() as i32));
        assert_eq!(sample.process_group.value, Some(pid));
        assert_eq!(
            sample.directory.value,
            Some(std::env::current_dir().unwrap())
        );
        assert_eq!(
            sample.args.value.unwrap(),
            [
                "",
                "--ignored",
                "--exact",
                "native::process_identity_fixture"
            ]
        );
        assert_eq!(
            sample.environment.value.unwrap(),
            ["FRAME_A=one", "FRAME_B="]
        );
        assert!(sample.start_identity.value.unwrap().contains(':'));
        assert_eq!(
            sample.executable.value.unwrap().file_name(),
            executable.file_name()
        );
        assert!(sample.resources.resident_bytes.value.is_some());
        assert!(sample.resources.cpu_user.value.is_some());
        let inventory = list(sample.session_id.value.unwrap());
        assert!(inventory.error.is_none(), "{:?}", inventory.error);
        assert!(inventory.items.iter().any(|item| item.pid == pid));
    }
    #[test]
    fn group_exit_distinguishes_live_descendants_zombies_and_reaped_leaders() {
        let live = group("sleep 60");
        assert!(!group_exited(live.pid()).unwrap());
        let descendant = group("sleep 60 & exit 0");
        let pid = descendant.pid();
        await_zombie(pid);
        assert!(!group_exited(pid).unwrap());
        let mut exited = group("exit 0");
        let pid = exited.pid();
        await_zombie(pid);
        assert!(group_exited(pid).unwrap());
        exited.reap();
        assert!(group_exited(pid).unwrap());
        for pid in [0, -1] {
            assert_eq!(
                group_exited(pid).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert!(read(pid).start_identity.value.is_none());
        }
    }
}
