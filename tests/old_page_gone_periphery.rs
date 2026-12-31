//! Spec 307: the old dashboard page is gone, from every address of the dashboard, from the binary
//! and from the repository. Driven over the built binary and the files git tracks.

use crate::common::fixtures::git_out;
use crate::common::repo::repo_root;
use crate::common::rigger_bin;
use crate::common::served::http_probe;
use crate::console_page::dash_over;

/// Text the old page held and nothing else in the product does: the token its state took the place
/// of, the name its script kept that state under, and the panel its map was drawn in.
const OLD_PAGE: [&str; 3] = ["__RIGGER_STATE__", "EMBEDDED_STATE", "id=\"kgpanel\""];

/// The text of [`OLD_PAGE`] that `text` holds.
fn old_page_in(text: &str) -> Vec<&'static str> {
    (OLD_PAGE.into_iter())
        .filter(|held| text.contains(held))
        .collect()
}

/// GIVEN a dashboard serving a project, WHEN a person opens an address the old page was at, one
/// naming another project, the console's own, or the old page's file by name, THEN none answers the
/// old page: each answers the console, and the file's name answers nothing.
#[test]
fn no_address_of_the_dashboard_answers_the_old_page() {
    let (project, state) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_dash, served) = dash_over(project.path(), state.path());
    let console = "<title>Rigger Mission Control</title>";
    let rows = [
        ("/", "HTTP/1.1 200 OK", true),
        ("/index.html", "HTTP/1.1 200 OK", true),
        ("/?instance=another-project", "HTTP/1.1 200 OK", true),
        ("/console", "HTTP/1.1 200 OK", true),
        ("/dash.html", "HTTP/1.1 404 Not Found", false),
    ];
    for (address, status, opens_console) in rows {
        let answer = http_probe(&served, address).expect("the dash answers");
        assert_eq!(
            (answer.lines().next(), answer.contains(console)),
            (Some(status), opens_console),
            "{address}"
        );
        assert_eq!(old_page_in(&answer), [""; 0], "{address}");
    }
}

/// The binary a person runs holds none of the old page's text.
#[test]
fn the_binary_holds_none_of_the_old_page() {
    let binary = std::fs::read(rigger_bin()).unwrap();
    assert_eq!(old_page_in(&String::from_utf8_lossy(&binary)), [""; 0]);
}

/// The repository tracks no file of the old page's name.
#[test]
fn the_repository_holds_no_file_of_the_old_page() {
    let tracked = git_out(repo_root(), &["ls-files", "--", ":(glob)**/dash.html"]);
    assert_eq!(tracked, "");
}
