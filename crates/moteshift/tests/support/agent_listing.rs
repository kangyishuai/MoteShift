//! Synthetic child for the Rust status adapter. It has no agent or network.
use std::io::{Read, Write};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("hold-output") {
        std::fs::write("held", "test").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3400));
        let failed = std::io::stdout()
            .write_all(b"late")
            .and_then(|_| std::io::stdout().flush())
            .is_err();
        if failed {
            std::fs::write("closed", "closed").unwrap();
        }
        return;
    }
    assert_eq!(
        std::env::args().skip(1).collect::<Vec<_>>(),
        ["agents", "--json"]
    );
    assert!(std::env::var_os("MOTESHIFT_CLAUDE_BINARY").is_none());
    assert_eq!(std::env::var("CLAUDE_CODE_SIMPLE").as_deref(), Ok("1"));
    assert_eq!(std::io::stdin().read(&mut [0]).ok(), Some(0));
    let scenario = std::fs::read_to_string("case").unwrap();
    std::fs::write("observed", "one").unwrap();
    let sample = r#"[{"kind":"interactive","startedAt":1760000000000,"cwd":"/synthetic","sessionId":"12345678-1234-4234-8234-123456789012","status":"waiting","waitingFor":"input needed","pid":1616}]"#;
    match scenario.as_str() {
        "read" => println!("{sample}"),
        "inherited" => {
            println!("{sample}");
            let _writer = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("hold-output")
                .spawn()
                .unwrap();
        }
        "over" => std::io::stdout().write_all(&vec![b'x'; 524289]).unwrap(),
        "failure" => {
            println!("{sample}");
            std::process::exit(3);
        }
        "hang" => std::thread::sleep(std::time::Duration::from_secs(15)),
        _ => panic!("unknown synthetic case"),
    }
}
