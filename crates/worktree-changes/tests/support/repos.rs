//! Synthetic comparisons shared by the walk fixtures, the golden walk test
//! and the unit characterization: only `git` and the standard library, so
//! any revision of the code can rebuild them.
#![allow(dead_code)]
use std::{fs, path::Path, process::Command};

/// One comparison: its repository, the base it is compared from, and
/// whether its target is the working tree (else `HEAD`).
pub struct Fixture {
    pub name: &'static str,
    pub dir: tempfile::TempDir,
    pub base: &'static str,
    pub working_tree: bool,
}

/// `git` free of the repository a hook runs in: a pre-commit hook exports
/// `GIT_DIR`/`GIT_INDEX_FILE`, which would point fixture commands at the
/// real repository.
pub fn command() -> Command {
    let mut command = Command::new("git");
    for variable in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        command.env_remove(variable);
    }
    command
}

pub fn git(root: &Path, args: &[&str]) {
    let output = command().arg("-C").arg(root).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?} failed");
}

pub fn write(root: &Path, path: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn repo(base: &[(&str, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "fixture@example.org"]);
    git(root, &["config", "user.name", "Fixture"]);
    for (path, contents) in base {
        write(root, path, contents);
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    dir
}

fn ledger(lines: usize, edit: impl Fn(usize) -> Option<String>) -> String {
    (1..=lines)
        .map(|n| edit(n).unwrap_or_else(|| format!("    let entry_{n} = entry({n});\n")))
        .collect()
}

fn inventory() -> String {
    let long_body: String = (1..=70)
        .map(|n| format!("        total += self.items[{n} % self.items.len()].count;\n"))
        .collect();
    format!(
        "use std::collections::BTreeMap;\nuse std::fmt;\n\n\
         /// Stock on hand.\n#[derive(Debug, Default)]\npub struct Inventory {{\n    items: Vec<Item>,\n    index: BTreeMap<String, usize>,\n}}\n\n\
         #[derive(Debug)]\npub struct Item {{\n    name: String,\n    count: u32,\n}}\n\n\
         impl Inventory {{\n    pub fn add(&mut self, name: &str, count: u32) {{\n        self.index.insert(name.into(), self.items.len());\n        self.items.push(Item {{ name: name.into(), count }});\n    }}\n\n\
             pub fn total(&self) -> u32 {{\n        let mut total = 0;\n{long_body}        total\n    }}\n\n\
             pub fn get(&self, name: &str) -> Option<&Item> {{\n        self.index.get(name).map(|&i| &self.items[i])\n    }}\n}}\n\n\
         impl fmt::Display for Inventory {{\n    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{\n        write!(f, \"{{}} items\", self.items.len())\n    }}\n}}\n\n\
         #[cfg(test)]\nmod tests {{\n    use super::*;\n\n    #[test]\n    fn adds() {{\n        let mut inventory = Inventory::default();\n        inventory.add(\"bolt\", 3);\n        assert_eq!(inventory.get(\"bolt\").unwrap().count, 3);\n    }}\n}}\n"
    )
}

const CART: &str = "import { price } from \"./price\";\nimport type { Item } from \"./item\";\n\nexport interface Line {\n  item: Item;\n  quantity: number;\n}\n\nexport class Cart {\n  private lines: Line[] = [];\n\n  add(item: Item, quantity = 1): void {\n    const line = this.lines.find((l) => l.item.id === item.id);\n    if (line) line.quantity += quantity;\n    else this.lines.push({ item, quantity });\n  }\n\n  remove(id: string): void {\n    this.lines = this.lines.filter((l) => l.item.id !== id);\n  }\n\n  total(): number {\n    return this.lines.reduce((sum, l) => sum + price(l.item) * l.quantity, 0);\n  }\n}\n\nexport function emptyCart(): Cart {\n  return new Cart();\n}\n";

/// Functions long enough that no two merge into one block.
fn python(functions: &[&str], body: usize, trailing_newline: bool) -> String {
    let mut text = String::from("import csv\nimport sys\n\n");
    for name in functions {
        text.push_str(&format!("\ndef {name}(rows):\n"));
        for n in 0..body {
            text.push_str(&format!("    rows = [row for row in rows if row != {n}]\n"));
        }
        text.push_str("    return rows\n\n");
    }
    text.push_str("\nif __name__ == \"__main__\":\n    main(sys.argv)");
    if trailing_newline {
        text.push('\n');
    }
    text
}

fn elixir(functions: &[&str], body: usize) -> String {
    let mut text =
        String::from("defmodule Shop.Ledger do\n  @moduledoc \"Entries.\"\n\n  alias Shop.Repo\n");
    for name in functions {
        text.push_str(&format!("\n  @doc \"{name}\"\n  def {name}(entry) do\n"));
        for n in 0..body {
            text.push_str(&format!("    entry = Map.put(entry, :step_{n}, {n})\n"));
        }
        text.push_str("    Repo.update(entry)\n  end\n");
    }
    text.push_str("end\n");
    text
}

fn javascript(functions: &[&str], body: usize) -> String {
    let mut text = String::from("export const small = 1;\nexport const medium = 2;\n");
    for name in functions {
        text.push_str(&format!("\nexport function {name}(value) {{\n"));
        for n in 0..body {
            text.push_str(&format!("  value = value + {n};\n"));
        }
        text.push_str("  return value;\n}\n");
    }
    text
}

const REPORT: &str = "import csv\nimport sys\n\n\ndef read(path):\n    with open(path) as handle:\n        return list(csv.DictReader(handle))\n\n\ndef summarize(rows):\n    totals = {}\n    for row in rows:\n        totals[row[\"name\"]] = totals.get(row[\"name\"], 0) + int(row[\"count\"])\n    return totals\n\n\ndef main():\n    rows = read(sys.argv[1])\n    for name, total in sorted(summarize(rows).items()):\n        print(name, total)\n\n\nif __name__ == \"__main__\":\n    main()";

const ACCOUNTS: &str = "defmodule Shop.Accounts do\n  @moduledoc \"Accounts and their balances.\"\n\n  alias Shop.Repo\n\n  @doc \"Opens an account.\"\n  def open(name) do\n    Repo.insert(%{name: name, balance: 0})\n  end\n\n  @doc \"Deposits an amount.\"\n  def deposit(account, amount) when amount > 0 do\n    Repo.update(%{account | balance: account.balance + amount})\n  end\n\n  defp audit(account) do\n    IO.inspect(account)\n  end\nend\n";

const WIDGETS: &str = "export const small = 1;\nexport const medium = 2;\n\nexport function scale(value) {\n  return value * 2;\n}\n\nexport function shrink(value) {\n  return value / 2;\n}\n";

/// The fixture comparisons, built in temporary repositories.
pub fn comparisons() -> Vec<Fixture> {
    let mut out = Vec::new();

    let ledger_base = format!("fn ledger() {{\n{}}}\n", ledger(40, |_| None));
    let base = [
        ("src/ledger.rs", ledger_base),
        ("lib/notes.py", "def note():\n    return 1\n".into()),
        (
            "docs/guide.md",
            "# Guide\n\nRead this first.\n\nThen this.\n".into(),
        ),
    ];
    let dir = repo(&base);
    let root = dir.path();
    write(
        root,
        "src/ledger.rs",
        format!(
            "fn ledger() {{\n{}}}\n",
            ledger(40, |n| match n {
                2 => Some("    let opening = entry(0);\n".into()),
                17 | 18 => Some(String::new()),
                31 => Some(format!(
                    "    let entry_{n} = entry({n}).max(0);\n    let audited = true;\n"
                )),
                _ => None,
            })
        ),
    );
    fs::remove_file(root.join("lib/notes.py")).unwrap();
    git(root, &["mv", "docs/guide.md", "docs/manual.md"]);
    write(
        root,
        "docs/manual.md",
        "# Manual\n\nRead this first.\n\nThen this.\n",
    );
    write(root, "src/inventory.rs", inventory());
    write(root, "web/cart.ts", CART);
    write(root, "tools/report.py", REPORT);
    write(
        root,
        "tools/filters.py",
        python(&["first", "second", "third"], 12, false),
    );
    write(
        root,
        "lib/shop/ledger.ex",
        elixir(&["open", "close", "audit", "settle"], 9),
    );
    write(root, "lib/shop/accounts.ex", ACCOUNTS);
    write(root, "notes/todo.md", "- ship\n- test\n");
    write(root, "assets/logo.bin", [0u8, 159, 146, 150, 0, 1]);
    write(root, "empty.txt", "");
    write(root, "src/tiny.rs", "pub fn tiny() {}\n");
    out.push(Fixture {
        name: "working_tree",
        dir,
        base: "HEAD",
        working_tree: true,
    });

    let dir = repo(&[("README.md", "# Widgets\n".into())]);
    let root = dir.path();
    write(root, "src/widgets.js", WIDGETS);
    write(
        root,
        "src/scale.js",
        javascript(&["grow", "shrink", "flip", "turn", "spin"], 14),
    );
    write(root, "src/rows.py", python(&["keep", "drop"], 30, true));
    write(root, "src/one_line.py", "VALUE = 1\n");
    write(root, "README.md", "# Widgets\n\nSmall and medium.\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "widgets"]);
    out.push(Fixture {
        name: "commits",
        dir,
        base: "HEAD~1",
        working_tree: false,
    });
    out
}
