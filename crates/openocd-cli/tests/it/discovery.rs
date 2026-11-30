//! The discovery commands. `adapters` and `transports` use the scripted server. `configs`
//! reads a script directory that the test makes, and needs no server.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::server::{Script, Server};
use super::tool::{Run, ocdctl};

/// Gives each script directory of this process its own number.
static NEXT_DIRECTORY: AtomicU32 = AtomicU32::new(0);

/// A directory with config scripts. The directory is removed when the value is dropped.
struct Scripts {
    /// The path of the directory.
    root: PathBuf,
}

impl Scripts {
    /// Makes a directory with one script of each kind. The names are unique to the tests,
    /// because the search path can also have the directories of the user.
    fn new() -> Self {
        let number = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let name = format!("ocdctl-test-{}-{number}", std::process::id());
        let scripts = Self {
            root: std::env::temp_dir().join(name),
        };

        scripts.write("interface/ocdctl-e2e-adapter.cfg", "adapter driver dummy\n");
        scripts.write("target/ocdctl-e2e-cpu.cfg", "# no references\n");
        scripts.write(
            "board/ocdctl-e2e-board.cfg",
            "source [find interface/ocdctl-e2e-adapter.cfg]\nsource [find target/ocdctl-e2e-cpu.cfg]\n",
        );
        scripts.write("ocdctl-e2e-top.cfg", "");

        scripts
    }

    /// Writes one file below the directory.
    fn write(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Runs `ocdctl configs` with this directory as a search directory.
    ///
    /// The OpenOCD binary is a path that does not exist, so its default directories do
    /// not exist too.
    fn configs(&self, arguments: &[&str]) -> Run {
        let root = self.root.to_str().unwrap();
        let binary = self.root.join("bin").join("openocd");
        let mut all = vec!["-s", root, "--openocd", binary.to_str().unwrap(), "configs"];
        all.extend(arguments);

        ocdctl(&all)
    }
}

impl Drop for Scripts {
    fn drop(&mut self) {
        // A directory that stays behind is in the temporary directory of the system.
        drop(fs::remove_dir_all(&self.root));
    }
}

/// Returns the names in the `configs` array of a JSON result.
fn names(document: &Value) -> Vec<String> {
    document["configs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|config| config["name"].as_str().unwrap().to_owned())
        .collect()
}

/// `adapters` lists the adapter drivers, one on each line or as a JSON array.
#[test]
fn adapters_are_listed() {
    let reply = "The following debug adapters are available:\n1: dummy\n2: ftdi\n";
    let server = Server::start(Script::new().reply("adapter list", reply));
    let address = server.address();

    let text = ocdctl(&["--attach", &address, "adapters"]);
    let json = ocdctl(&["--attach", &address, "--json", "adapters"]);

    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(text.stdout, "dummy\nftdi\n");
    assert_eq!(json.json(), json!({ "adapters": ["dummy", "ftdi"] }));
}

/// `transports` lists the transports, one on each line or as a JSON array.
#[test]
fn transports_are_listed() {
    let reply = "The following transports are available:\n\tjtag\n\tswd\n";
    let server = Server::start(Script::new().reply("transport list", reply));
    let address = server.address();

    let text = ocdctl(&["--attach", &address, "transports"]);
    let json = ocdctl(&["--attach", &address, "--json", "transports"]);

    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(text.stdout, "jtag\nswd\n");
    assert_eq!(json.json(), json!({ "transports": ["jtag", "swd"] }));
}

/// A reply in a format that the library does not know gives the exit code 1.
#[test]
fn unexpected_reply_has_code_1() {
    let server = Server::start(Script::new().reply("adapter list", "no headline"));

    let run = ocdctl(&["--attach", &server.address(), "--json", "adapters"]);

    assert_eq!(run.code, 1, "{}", run.stderr);
    assert_eq!(run.error()["kind"], "failure");
}

/// `configs` lists the scripts of a `-s` directory with kind, name and path, and needs no
/// OpenOCD.
#[test]
fn configs_lists_the_scripts() {
    let scripts = Scripts::new();

    let json = scripts.configs(&["--json"]);
    let text = scripts.configs(&[]);

    assert_eq!(json.code, 0, "{}", json.stderr);
    let document = json.json();
    let board = document["configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|config| config["name"] == "board/ocdctl-e2e-board.cfg")
        .unwrap();
    assert_eq!(board["kind"], "board");
    assert!(
        board["path"]
            .as_str()
            .unwrap()
            .ends_with("ocdctl-e2e-board.cfg"),
        "{board}"
    );

    let names = names(&document);
    for name in [
        "interface/ocdctl-e2e-adapter.cfg",
        "target/ocdctl-e2e-cpu.cfg",
        "ocdctl-e2e-top.cfg",
    ] {
        assert!(
            names.contains(&name.to_owned()),
            "{name} is not in {names:?}"
        );
    }

    assert_eq!(text.code, 0, "{}", text.stderr);
    assert!(text.stdout.starts_with("KIND"), "{}", text.stdout);
    assert!(
        text.stdout.contains("interface/ocdctl-e2e-adapter.cfg"),
        "{}",
        text.stdout
    );
}

/// The kind and the query select scripts. The query ignores the case.
#[test]
fn configs_filters_by_kind_and_query() {
    let scripts = Scripts::new();

    let boards = scripts.configs(&["--json", "board"]).json();
    let other = scripts.configs(&["--json", "other", "OCDCTL-E2E"]).json();
    let query = scripts.configs(&["--json", "all", "ocdctl-e2e"]).json();
    let none = scripts.configs(&["all", "ocdctl-e2e-no-such-script"]);

    assert!(
        names(&boards).contains(&"board/ocdctl-e2e-board.cfg".to_owned()),
        "{boards}"
    );
    assert!(
        boards["configs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|config| config["kind"] == "board"),
        "{boards}"
    );
    assert_eq!(names(&other), ["ocdctl-e2e-top.cfg"]);
    assert_eq!(
        names(&query),
        [
            "board/ocdctl-e2e-board.cfg",
            "interface/ocdctl-e2e-adapter.cfg",
            "ocdctl-e2e-top.cfg",
            "target/ocdctl-e2e-cpu.cfg"
        ]
    );
    assert_eq!(none.stdout, "no config scripts\n");
}

/// `--refs` shows the script names that a config script pulls in.
#[test]
fn refs_shows_the_references() {
    let scripts = Scripts::new();

    let json = scripts.configs(&["--json", "--refs", "board/ocdctl-e2e-board.cfg"]);
    let text = scripts.configs(&["--refs", "board/ocdctl-e2e-board.cfg"]);
    let leaf = scripts.configs(&["--refs", "target/ocdctl-e2e-cpu.cfg"]);

    assert_eq!(json.code, 0, "{}", json.stderr);
    let document = json.json();
    assert_eq!(document["script"], "board/ocdctl-e2e-board.cfg");
    assert!(document["path"].is_string(), "{document}");
    assert_eq!(
        document["references"],
        json!([
            "interface/ocdctl-e2e-adapter.cfg",
            "target/ocdctl-e2e-cpu.cfg"
        ])
    );
    assert_eq!(
        text.stdout,
        "interface/ocdctl-e2e-adapter.cfg\ntarget/ocdctl-e2e-cpu.cfg\n"
    );
    assert_eq!(leaf.stdout, "no references\n");
}

/// A script that is not in the search path gives the exit code 1. `--refs` together with
/// a kind, and a kind that does not exist, are usage errors.
#[test]
fn configs_errors() {
    let scripts = Scripts::new();

    let missing = scripts.configs(&["--refs", "board/ocdctl-e2e-none.cfg"]);
    let both = scripts.configs(&["board", "--refs", "board/ocdctl-e2e-board.cfg"]);
    let kind = scripts.configs(&["boards"]);

    assert_eq!(missing.code, 1, "{}", missing.stderr);
    assert!(
        missing.stderr.contains("is not in the search path"),
        "{}",
        missing.stderr
    );
    assert_eq!(both.code, 2, "{}", both.stderr);
    assert_eq!(kind.code, 2, "{}", kind.stderr);
}
