use std::fs;
use std::process::Command;

#[test]
fn log_is_opt_in_and_appends_startup_errors() {
    let dir = std::env::temp_dir().join(format!("vz-error-log-{}", std::process::id()));
    fs::create_dir(&dir).expect("create working directory");
    let log_path = dir.join("vz_error.log");
    let run = |log: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vz"));
        command.current_dir(&dir).arg("--release-restore");
        if log {
            command.arg("--log");
        }
        command.output().expect("run vz")
    };

    let without_log = run(false);
    let log_created_without_flag = log_path.exists();
    let first_run = run(true);
    let second_run = run(true);
    let log = fs::read_to_string(log_path);
    fs::remove_dir_all(&dir).expect("remove working directory");

    assert_eq!(without_log.status.code(), Some(1));
    assert!(!log_created_without_flag);
    assert_eq!(first_run.status.code(), Some(1));
    assert_eq!(second_run.status.code(), Some(1));
    let log = log.expect("read log");
    assert_eq!(log.matches("VZ Editor").count(), 2);
    assert_eq!(log.matches("リリース処理:").count(), 2);
}
