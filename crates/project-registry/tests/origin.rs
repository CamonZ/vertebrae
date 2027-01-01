//! Remotes are built from a known host, port and path, so that the expected
//! origin comes from the generator and never from parsing.

use hegel::{TestCase, generators as gs};
use vertebrae_project_registry::RepositoryOrigin;

fn origin(remote: &str) -> Option<String> {
    RepositoryOrigin::from_remote(remote).map(|origin| origin.as_str().to_owned())
}

fn word(tc: &TestCase) -> String {
    let letters: Vec<char> = ('a'..='z').chain('A'..='Z').chain('0'..='9').collect();
    (0..tc.draw(gs::integers::<usize>().min_value(1).max_value(6)))
        .map(|_| tc.draw(gs::sampled_from(letters.clone())))
        .collect()
}

fn words(tc: &TestCase, separator: &str) -> String {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    let words: Vec<String> = (0..count).map(|_| word(tc)).collect();
    words.join(separator)
}

#[hegel::test]
fn every_spelling_of_a_repository_has_one_origin_without_credentials(tc: TestCase) {
    let (host, path) = (words(&tc, "."), words(&tc, "/"));
    let port = tc.draw(gs::integers::<u16>().min_value(1));
    let end = tc.draw(gs::sampled_from(vec!["", "/", ".git", ".git/"]));
    let secret = format!("SECRET-{}", word(&tc));
    let logins = [
        String::new(),
        format!("{secret}@"),
        format!("git:{secret}@"),
        format!(":{secret}@"),
        format!("git:{secret}%40@"),
        format!("git:{secret}@{secret}@"),
    ];
    let login = tc.draw(gs::sampled_from(logins.to_vec()));
    let expected = format!("{}/{path}", host.to_lowercase());

    for remote in [
        format!("https://{login}{host}/{path}{end}"),
        format!("HTTPS://{login}{host}:443//{path}{end}"),
        format!("http://{login}{host}:80/{path}{end}"),
        format!("git://{login}{host}:9418/{path}{end}"),
        format!("ssh://{login}{host}:22/{path}{end}"),
        format!("{secret}@{host}:{path}{end}"),
        format!("{host}:/{path}{end}"),
    ] {
        let found = RepositoryOrigin::from_remote(&remote);
        assert_eq!(
            found.as_ref().map(RepositoryOrigin::as_str),
            Some(&*expected)
        );
        assert!(!format!("{found:?}").contains("SECRET"));
    }

    if ![22, 80, 443, 9418].contains(&port) {
        let ported = format!("{}:{port}/{path}", host.to_lowercase());
        for scheme in ["ssh", "https", "http", "git"] {
            let remote = format!("{scheme}://{login}{host}:{port}/{path}{end}");
            assert_eq!(origin(&remote).as_ref(), Some(&ported));
        }
    }

    // A fork has another owner on the same server.
    let fork = origin(&format!("https://{host}/fork-of-{path}"));
    assert!(fork.is_some() && fork != Some(expected));
}

#[test]
fn what_names_no_repository_on_a_server_has_no_origin() {
    for remote in [
        "",
        "/srv/repo",
        "../repo",
        "github.com/team/app",
        "file:///srv/repo",
        "C:\\repo",
        "https://example.com",
        "https://example.com/",
        "https://example.com:0/a",
        "https://example.com:65536/a",
        "https://example.com:+80/a",
        "https://example.com:/a",
        "https://example.com/a//b",
        "https://example.com/a/../b",
        "https://example.com/a b",
        "https://example.com/a\n",
        "https://example.com/a?access_token=secret",
        "https://example.com/a#secret",
        "https://user/secret@example.com/a",
        "https://[::1]/a",
        "user:secret@example.com:a",
        "ssh://git@example.com:team/app",
        "ext::sh -c true",
    ] {
        assert_eq!(origin(remote), None, "{remote:?}");
    }
}
