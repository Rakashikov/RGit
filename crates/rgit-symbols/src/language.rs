/// Languages whose files can refer to each other, or are written alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Php,
    /// JavaScript, TypeScript, and components with a script in them.
    Script,
    /// Java, Kotlin and Scala.
    Java,
    CSharp,
    Swift,
    Dart,
    Go,
    Rust,
    C,
    Python,
    Ruby,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Language {
    pub family: Family,
    /// Only what is between `<script>` and `</script>` is code. The file itself is a component.
    pub is_component: bool,
}

impl Language {
    /// Guessed from the file name. `None` when nothing can be found in such a file.
    pub fn of(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit('/').next()?.rsplit_once('.')?;
        let family = match extension.to_ascii_lowercase().as_str() {
            "php" => Family::Php,
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" => {
                Family::Script
            }
            "java" | "kt" | "kts" | "scala" => Family::Java,
            "cs" => Family::CSharp,
            "swift" => Family::Swift,
            "dart" => Family::Dart,
            "go" => Family::Go,
            "rs" => Family::Rust,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" => Family::C,
            "py" | "pyi" => Family::Python,
            "rb" | "rake" => Family::Ruby,
            _ => return None,
        };
        Some(Self {
            family,
            is_component: matches!(extension, "vue" | "svelte"),
        })
    }
}
