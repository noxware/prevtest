mod tests {
    use std::{fs, io::Write};

    #[test]
    fn reads_greeting() {
        record_execution("reads_greeting");
        let greeting = fs::read_to_string("greeting.txt").unwrap();
        let expected = std::env::var("EXPECTED_GREETING").unwrap_or_else(|_| "hello".into());
        assert_eq!(greeting.trim(), expected);
    }

    #[test]
    fn reads_number() {
        record_execution("reads_number");
        let output =
            std::process::Command::new(std::env::var_os("CARGO_BIN_EXE_example-tests").unwrap())
                .output()
                .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let number: u32 = text.trim().parse().unwrap();
        println!("number: {number}");
        eprintln!("checking number");
        assert_eq!(number, 42);
    }

    fn record_execution(name: &str) {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("executions")
            .unwrap()
            .write_all(format!("{name}\n").as_bytes())
            .unwrap();
    }
}
