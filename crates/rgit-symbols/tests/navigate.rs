//! A click on a name, and where it leads.
#![expect(clippy::expect_used, reason = "a test that fails should say why")]

use std::sync::Arc;

use rgit_symbols::{Language, Place, Symbols, outline};

fn symbols(files: &[(&str, &str)]) -> Symbols {
    let files = files.iter().map(|(path, text)| {
        let language = Language::of(path).expect("a known language");
        ((*path).into(), Arc::new(outline(text, language)))
    });
    Symbols::new(files.collect())
}

/// Clicks the name between `«` and `»` in the first file. Answers with `path:line name`.
fn go(files: &[(&str, &str)]) -> Vec<String> {
    let (path, marked) = files[0];
    let at = marked.find('«').expect("a marked name");
    let text = marked.replace(['«', '»'], "");
    let before = &text[..at];
    let line = u32::try_from(before.matches('\n').count()).expect("a short file") + 1;
    let column = at - before.rfind('\n').map_or(0, |ix| ix + 1);
    let mut all = files.to_vec();
    all[0].1 = &text;
    let answer = symbols(&all).find(path, &text, Place::In { line, column });
    let hits = answer.map(|one| one.hits).unwrap_or_default();
    let shown = hits
        .iter()
        .map(|hit| format!("{}:{} {}", hit.path, hit.line, hit.name));
    shown.collect()
}

const USER: (&str, &str) = (
    "app/Models/User.php",
    "<?php\nnamespace App\\Models;\nclass User extends Model {\n    use Notifies;\n    public Team $team;\n    public function rename(string $to): static { return $this; }\n    public static function find(int $id): self {}\n}\n",
);
const OTHER_USER: (&str, &str) = (
    "app/Http/User.php",
    "<?php\nnamespace App\\Http;\nclass User {\n    public function rename() {}\n}\n",
);
const MODEL: (&str, &str) = (
    "app/Models/Model.php",
    "<?php\nnamespace App\\Models;\nabstract class Model {\n    const KEY = 1;\n    public function save(): bool {}\n}\ntrait Notifies {\n    public function notify() {}\n}\nclass Team {\n    public function owner(): User {}\n}\n",
);

fn php(body: &str) -> Vec<String> {
    let text = format!(
        "<?php\nnamespace App\\Jobs;\nuse App\\Models\\User;\nuse App\\Models\\{{Model, Team as Group}};\nclass Job {{\n    public function __construct(private User $user) {{}}\n    public function run(User $given, $any) {{\n{body}\n    }}\n    private function done() {{}}\n}}\n"
    );
    go(&[("app/Jobs/Job.php", &text), USER, OTHER_USER, MODEL])
}

#[test]
fn a_php_class_is_the_imported_one() {
    assert_eq!(php("new «User»();"), ["app/Models/User.php:3 User"]);
    assert_eq!(php("«Group»::class;"), ["app/Models/Model.php:10 Team"]);
    assert_eq!(
        php("new \\App\\Http\\«User»();").len(),
        1,
        "a full name needs no import"
    );
}

#[test]
fn an_import_leads_to_what_it_imports() {
    let import = |text: &str| {
        let text = format!("<?php\nnamespace App\\Jobs;\n{text}\n");
        go(&[("app/Jobs/Job.php", &text), USER, OTHER_USER, MODEL])
    };
    let user = ["app/Models/User.php:3 User"];
    assert_eq!(import("use App\\Models\\«User»;"), user);
    assert_eq!(import("use «App»\\Models\\User as Person;"), user);
    assert_eq!(import("use App\\Models\\User as «Person»;"), user);
    assert_eq!(import("use App\\Models\\{Team, «User»};"), user);
}

#[test]
fn a_php_member_belongs_to_the_type_of_its_object() {
    let rename = ["app/Models/User.php:6 rename"];
    assert_eq!(php("$given->«rename»('a');"), rename);
    assert_eq!(php("$this->user->«rename»('a');"), rename);
    assert_eq!(php("User::find(1)->rename('b')->«rename»('a');"), rename);
    assert_eq!(php("$a = User::find(1);\n$a->«rename»('a');"), rename);
    assert_eq!(php("$a = new User;\n$a?->«rename»('a');"), rename);
    assert_eq!(php("(new User())->«rename»('a');"), rename);
    assert_eq!(php("$given->team->owner()->«rename»('a');"), rename);
    assert_eq!(php("/** @var User $any */\n$any->«rename»('a');"), rename);
}

#[test]
fn a_php_member_can_be_inherited() {
    assert_eq!(php("$given->«save»();"), ["app/Models/Model.php:5 save"]);
    assert_eq!(
        php("$given->«notify»();"),
        ["app/Models/Model.php:8 notify"]
    );
    assert_eq!(php("User::«KEY»;"), ["app/Models/Model.php:4 KEY"]);
    assert_eq!(php("$this->«done»();"), ["app/Jobs/Job.php:10 done"]);
}

#[test]
fn an_unknown_object_offers_every_method_of_that_name() {
    assert_eq!(php("$any->«rename»();").len(), 2);
}

#[test]
fn a_variable_leads_to_where_it_begins() {
    assert_eq!(php("$a = 1;\necho «$a»;"), ["app/Jobs/Job.php:8 $a"]);
    assert_eq!(php("echo «$given»;"), ["app/Jobs/Job.php:7 $given"]);
}

#[test]
fn a_php_callable_names_a_method() {
    assert_eq!(
        php("[User::class, '«rename»'];"),
        ["app/Models/User.php:6 rename"]
    );
}

#[test]
fn keywords_lead_nowhere() {
    assert!(php("«return» 1;").is_empty());
    assert!(php("$given->«nothing»();").is_empty());
}

const STORE: (&str, &str) = (
    "src/stores/users.ts",
    "export interface User { id: number }\nexport class Store {\n  load(): User { }\n}\nexport const useUsers = () => {}\nexport default function start() {}\n",
);

#[test]
fn script_names_follow_their_imports() {
    let index = ("src/stores/index.ts", "export * from './users'\n");
    let go = |text: &str| go(&[("src/pages/main.ts", text), STORE, index]);
    assert_eq!(
        go("import { useUsers } from '@/stores/users'\n«useUsers»()\n"),
        ["src/stores/users.ts:5 useUsers"]
    );
    assert_eq!(
        go("import { Store as S } from '../stores'\nconst s = new S()\ns.«load»()\n"),
        ["src/stores/users.ts:3 load"]
    );
    assert_eq!(
        go("import begin from '../stores/users'\n«begin»()\n"),
        ["src/stores/users.ts:6 start"]
    );
    assert!(go("import { ref } from 'vue'\n«ref»(1)\n").is_empty());
}

#[test]
fn a_vue_template_leads_to_components_and_the_script() {
    let card = ("src/components/UserCard.vue", "<template><b/></template>\n");
    let page = |name: &str| {
        format!(
            "<template>\n  {name}\n</template>\n<script setup lang=\"ts\">\nimport UserCard from '../components/UserCard.vue'\nfunction save() {{}}\n</script>\n"
        )
    };
    let go = |name: &str| go(&[("src/pages/Main.vue", &page(name)), card]);
    let found = ["src/components/UserCard.vue:1 UserCard"];
    assert_eq!(go("<«UserCard» />"), found);
    assert_eq!(go("<«user-card» />"), found);
    assert_eq!(go("<b @click=\"«save»\" />"), ["src/pages/Main.vue:6 save"]);
}

#[test]
fn other_languages_find_types_and_methods() {
    let go_files = [
        (
            "cmd/main.go",
            "package main\nimport \"x/store\"\nfunc main() {\n\ts := store.«Open»()\n}\n",
        ),
        (
            "store/a.go",
            "package store\ntype DB struct {\n\tname string\n}\nfunc Open() *DB { return nil }\n",
        ),
        ("store/b.go", "package store\nfunc (d *DB) Close() {}\n"),
    ];
    assert_eq!(go(&go_files), ["store/a.go:5 Open"]);
    let mut method = go_files;
    method[0].1 =
        "package main\nimport \"x/store\"\nfunc main() {\n\ts := store.Open()\n\ts.«Close»()\n}\n";
    assert_eq!(go(&method), ["store/b.go:2 Close"]);

    let rust = [
        (
            "src/main.rs",
            "use crate::repo::Repo;\nfn main() {\n    let repo = Repo::open();\n    repo.«close»();\n}\n",
        ),
        (
            "src/repo.rs",
            "pub struct Repo {\n    path: String,\n}\nimpl Repo {\n    pub fn open() -> Self { Self {} }\n    pub fn close(&self) {}\n}\n",
        ),
        (
            "src/other.rs",
            "pub struct Door;\nimpl Door {\n    pub fn close(&self) {}\n}\n",
        ),
    ];
    assert_eq!(go(&rust), ["src/repo.rs:6 close"]);

    let java = [
        (
            "src/a/Main.java",
            "package a;\nimport b.User;\nclass Main {\n    private User user;\n    void run() { user.«name»(); }\n}\n",
        ),
        (
            "src/b/User.java",
            "package b;\npublic class User {\n    public String name() { return null; }\n}\n",
        ),
        (
            "src/c/User.java",
            "package c;\npublic class User {\n    public String name() { return null; }\n}\n",
        ),
    ];
    assert_eq!(go(&java), ["src/b/User.java:3 name"]);

    let python = [
        (
            "app/main.py",
            "from app.users import User\n\ndef run(user: User):\n    user.«rename»()\n",
        ),
        (
            "app/users.py",
            "class Base:\n    def rename(self):\n        pass\n\nclass User(Base):\n    pass\n",
        ),
    ];
    assert_eq!(go(&python), ["app/users.py:2 rename"]);
}

#[test]
fn the_definition_itself_is_known_as_such() {
    let all = symbols(&[USER, MODEL]);
    let answer = all.find(USER.0, USER.1, Place::In { line: 3, column: 7 });
    let answer = answer.expect("a class");
    assert!(answer.is_definition);
    assert_eq!(answer.word, 6..10);
}

#[test]
fn a_removed_line_still_knows_types() {
    let all = symbols(&[USER, MODEL]);
    let place = Place::Loose {
        text: "    public ?Team $x;",
        column: 13,
    };
    let answer = all.find(USER.0, USER.1, place).expect("a class");
    assert_eq!(&*answer.hits[0].path, MODEL.0);
}

#[test]
fn broken_text_does_no_harm() {
    let files = [
        USER,
        STORE,
        ("a.go", "func ("),
        ("b.rs", "impl"),
        ("c.py", "class"),
        ("d.vue", "<script>class {"),
    ];
    for (path, text) in files {
        let language = Language::of(path).expect("a known language");
        for end in 0..=text.len() {
            if text.is_char_boundary(end) {
                outline(&text[..end], language);
                symbols(&[]).find(path, &text[..end], Place::In { line: 1, column: 0 });
            }
        }
    }
}

#[test]
fn a_variable_that_is_replaced_many_times_takes_no_time() {
    let steps = "$q = $q->where($q->raw($q));\n".repeat(400);
    let begun = std::time::Instant::now();
    php(&format!("$q = unknown();\n{steps}$q->«rename»();"));
    assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
}

/// Code is often unfinished, and sometimes no code at all.
#[test]
fn broken_code_does_no_harm() {
    let samples = [
        ("a.php", USER.1),
        ("b.php", MODEL.1),
        (
            "c.ts",
            "import { a as b } from './x'\nexport class A<T> extends B { x = (y: T) => { return `${this.x}` } }\nconst { q, r: [s] } = await f(b)\n",
        ),
        (
            "d.vue",
            "<template><user-card :a=\"b\"/></template>\n<script setup lang=\"ts\">\nconst b = ref(1) // é\n</script>\n",
        ),
        (
            "e.rs",
            "impl<'a> Foo<'a> { fn a(&self, b: &str) -> Option<Self> { let c = r#\"x\"#; 'x'; c.d::<u8>() } }\nmacro_rules! m { () => {} }\n",
        ),
        (
            "f.go",
            "package x\nfunc (a *B) C(d, e int) (f F, err error) { g := B{}; return g.C(1) }\n",
        ),
        (
            "g.py",
            "class A(B):\n    def c(self, d: E = 1) -> F:\n        \"\"\"текст\"\"\"\n        return self.c(d)\n",
        ),
        (
            "h.rb",
            "module A\n  class B < C\n    def d!(e) = e\n  end\nend\n",
        ),
        (
            "i.java",
            "package a.b;\n@X class A<T> { private B<T> c; D e(F f) { return this.c.g(f); } }\n",
        ),
        (
            "j.cs",
            "namespace A.B; record C(int D) : E { public F G { get; set; } }\n",
        ),
        (
            "k.c",
            "struct a { int b; };\nstatic struct a *c(int d) { struct a e; return &e; }\n",
        ),
        ("l.kt", "data class A(val b: B) { fun c(): D = b.e() }\n"),
    ];
    let mut seed = 7_usize;
    let mut chance = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % below.max(1)
    };
    for (path, text) in samples {
        let letters: Vec<_> = text.chars().collect();
        for _ in 0..300 {
            let mut broken = letters.clone();
            broken.drain(..chance(letters.len() / 2));
            broken.truncate(1 + chance(broken.len()));
            for _ in 0..chance(6) {
                let signs = [
                    '{', '}', '(', ')', '"', '\'', '`', '<', '\\', '/', '*', 'é', '\n', '$',
                ];
                broken.insert(chance(broken.len() + 1), signs[chance(signs.len())]);
            }
            let broken: String = broken.into_iter().collect();
            let all = symbols(&[(path, &broken), USER]);
            for (line, text) in (1..).zip(broken.split('\n')) {
                for (column, _) in text.char_indices() {
                    all.find(path, &broken, Place::In { line, column });
                    all.find(path, &broken, Place::Loose { text, column });
                }
            }
        }
    }
}
