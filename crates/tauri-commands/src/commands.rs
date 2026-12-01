use std::collections::HashMap;

use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{
    Attribute, Expr, ExprLit, File, Item, ItemFn, Lit, Macro, Meta, MetaNameValue, Path, Token,
    UseTree,
};

const MAX_REEXPORT_DEPTH: usize = 8;

pub(crate) struct Command {
    pub(crate) name: String,
    pub(crate) internal: bool,
}

pub(crate) fn read_commands(
    main_rs: &str,
    load_module: impl Fn(&[String]) -> Result<String, String>,
) -> Result<Vec<Command>, String> {
    let main_file = syn::parse_file(main_rs).map_err(|e| format!("main.rs: {e}"))?;
    let entries = handler_entries(&main_file)?;
    let mut modules = Modules {
        load: load_module,
        files: HashMap::from([(Vec::new(), main_file)]),
    };
    let mut commands: Vec<Command> = Vec::new();
    for entry in entries {
        let mut path: Vec<String> = entry
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        if entry.attrs.iter().any(|attr| !is_e2e_feature_cfg(attr)) {
            return Err(format!(
                "unsupported attribute on the handler `{}`: only #[cfg(feature = \"e2e\")] is handled",
                path.join("::")
            ));
        }
        let name = path.pop().unwrap_or_default();
        let command = resolve(&mut modules, &path, &name, MAX_REEXPORT_DEPTH)?;
        if commands.iter().any(|c| c.name == command.name) {
            return Err(format!("command `{}` is listed twice", command.name));
        }
        commands.push(command);
    }
    Ok(commands)
}

struct HandlerEntry {
    attrs: Vec<Attribute>,
    path: Path,
}

impl Parse for HandlerEntry {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        Ok(Self {
            attrs: input.call(Attribute::parse_outer)?,
            path: input.call(Path::parse_mod_style)?,
        })
    }
}

fn handler_entries(main_file: &File) -> Result<Vec<HandlerEntry>, String> {
    let mut finder = HandlerFinder { found: Vec::new() };
    finder.visit_file(main_file);
    let [handler] = finder.found.as_slice() else {
        return Err(format!(
            "main.rs must hold exactly one generate_handler! list, found {}",
            finder.found.len()
        ));
    };
    handler
        .parse_body_with(Punctuated::<HandlerEntry, Token![,]>::parse_terminated)
        .map(|entries| entries.into_iter().collect())
        .map_err(|e| format!("generate_handler!: {e}"))
}

struct HandlerFinder<'ast> {
    found: Vec<&'ast Macro>,
}

impl<'ast> Visit<'ast> for HandlerFinder<'ast> {
    fn visit_macro(&mut self, node: &'ast Macro) {
        if node
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "generate_handler")
        {
            self.found.push(node);
        }
    }
}

fn is_e2e_feature_cfg(attr: &Attribute) -> bool {
    if !attr.path().is_ident("cfg") {
        return false;
    }
    let Ok(condition) = attr.parse_args::<MetaNameValue>() else {
        return false;
    };
    condition.path.is_ident("feature")
        && matches!(
            &condition.value,
            Expr::Lit(ExprLit { lit: Lit::Str(feature), .. }) if feature.value() == "e2e"
        )
}

struct Modules<L> {
    load: L,
    files: HashMap<Vec<String>, File>,
}

impl<L: Fn(&[String]) -> Result<String, String>> Modules<L> {
    fn file(&mut self, module: &[String]) -> Result<&File, String> {
        if !self.files.contains_key(module) {
            let source = (self.load)(module)?;
            let parsed =
                syn::parse_file(&source).map_err(|e| format!("{}: {e}", module.join("::")))?;
            self.files.insert(module.to_vec(), parsed);
        }
        Ok(&self.files[module])
    }
}

fn resolve<L: Fn(&[String]) -> Result<String, String>>(
    modules: &mut Modules<L>,
    module: &[String],
    name: &str,
    depth: usize,
) -> Result<Command, String> {
    let file = modules.file(module)?;
    if let Some(function) = find_function(file, name) {
        return Ok(Command {
            name: name.to_owned(),
            internal: is_internal(&function.attrs, name)?,
        });
    }
    let reexport = depth
        .checked_sub(1)
        .and_then(|left| imported_path(file, module, name).map(|path| (path, left)));
    let Some((mut target, left)) = reexport else {
        return Err(format!(
            "cannot find the command `{name}` in module `{}`",
            module.join("::")
        ));
    };
    let target_name = target.pop().unwrap_or_default();
    resolve(modules, &target, &target_name, left)
}

fn find_function<'a>(file: &'a File, name: &str) -> Option<&'a ItemFn> {
    file.items.iter().find_map(|item| match item {
        Item::Fn(function) if function.sig.ident == name => Some(function),
        _ => None,
    })
}

fn is_internal(attrs: &[Attribute], function: &str) -> Result<bool, String> {
    let mut internal = false;
    for line in doc_lines(attrs) {
        let Some(rest) = line.trim().strip_prefix("@internal") else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            continue;
        }
        if rest.trim().is_empty() {
            return Err(format!(
                "command `{function}`: `@internal` must name the e2e spec that calls it"
            ));
        }
        internal = true;
    }
    Ok(internal)
}

fn doc_lines(attrs: &[Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
        .filter_map(|attr| match &attr.meta {
            Meta::NameValue(MetaNameValue {
                value:
                    Expr::Lit(ExprLit {
                        lit: Lit::Str(text),
                        ..
                    }),
                ..
            }) => Some(text.value()),
            _ => None,
        })
        .flat_map(|text| text.lines().map(str::to_owned).collect::<Vec<_>>())
        .collect()
}

fn imported_path(file: &File, module: &[String], name: &str) -> Option<Vec<String>> {
    let mut imports = HashMap::new();
    for item in &file.items {
        if let Item::Use(item_use) = item {
            collect_imports(&item_use.tree, &mut Vec::new(), &mut imports);
        }
    }
    let path = imports.remove(name)?;
    Some(absolute(module, &path))
}

fn collect_imports(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    imports: &mut HashMap<String, Vec<String>>,
) {
    match tree {
        UseTree::Path(step) => {
            prefix.push(step.ident.to_string());
            collect_imports(&step.tree, prefix, imports);
            prefix.pop();
        }
        UseTree::Name(name) => {
            let mut full = prefix.clone();
            full.push(name.ident.to_string());
            imports.insert(name.ident.to_string(), full);
        }
        UseTree::Rename(rename) => {
            let mut full = prefix.clone();
            full.push(rename.ident.to_string());
            imports.insert(rename.rename.to_string(), full);
        }
        UseTree::Group(group) => {
            for item in &group.items {
                collect_imports(item, prefix, imports);
            }
        }
        UseTree::Glob(_) => {}
    }
}

fn absolute(module: &[String], path: &[String]) -> Vec<String> {
    match path {
        [first, rest @ ..] if first == "crate" => rest.to_vec(),
        [first, rest @ ..] if first == "self" => [module, rest].concat(),
        [first, rest @ ..] if first == "super" => {
            let parent = module.split_last().map_or(&[][..], |(_, parent)| parent);
            absolute(parent, rest)
        }
        _ => [module, path].concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = r#"
        use diagnostics::export_diagnostics;

        #[tauri::command]
        fn local_command() {}

        fn main() {
            builder().invoke_handler(tauri::generate_handler![
                first_cmd::alpha_one,
                local_command,
                export_diagnostics,
                split_cmd::beta_two,
                #[cfg(feature = "e2e")]
                e2e_support::e2e_probe,
            ]);
        }
    "#;

    const FIRST_CMD: &str = r#"
        #[tauri::command]
        pub fn alpha_one() {}
    "#;

    const DIAGNOSTICS: &str = r#"
        #[tauri::command]
        pub async fn export_diagnostics() {}
    "#;

    const SPLIT_CMD: &str = r#"
        pub use inner::{beta_two as renamed_elsewhere, __cmd__beta_two};
        pub use self::inner::beta_two;
    "#;

    const SPLIT_CMD_INNER: &str = r#"
        /// Does beta.
        /// @internal 98-beta.spec.ts
        #[tauri::command]
        pub fn beta_two() {}
    "#;

    const E2E_SUPPORT: &str = r#"
        /// Reports the probe.
        ///
        /// @internal 99-probe.spec.ts
        #[tauri::command]
        pub fn e2e_probe() {}
    "#;

    fn load(module: &[String]) -> Result<String, String> {
        match module.join("::").as_str() {
            "first_cmd" => Ok(FIRST_CMD.to_owned()),
            "diagnostics" => Ok(DIAGNOSTICS.to_owned()),
            "split_cmd" => Ok(SPLIT_CMD.to_owned()),
            "split_cmd::inner" => Ok(SPLIT_CMD_INNER.to_owned()),
            "e2e_support" => Ok(E2E_SUPPORT.to_owned()),
            other => Err(format!("no module {other}")),
        }
    }

    fn summary(commands: &[Command]) -> Vec<(&str, bool)> {
        commands
            .iter()
            .map(|c| (c.name.as_str(), c.internal))
            .collect()
    }

    #[test]
    fn lists_local_imported_reexported_and_cfg_gated_commands_in_handler_order(
    ) -> Result<(), String> {
        let commands = read_commands(MAIN, load)?;
        assert_eq!(
            summary(&commands),
            vec![
                ("alpha_one", false),
                ("local_command", false),
                ("export_diagnostics", false),
                ("beta_two", true),
                ("e2e_probe", true),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_renamed_reexport_is_listed_under_the_name_of_the_function() -> Result<(), String> {
        let source = "fn main() { x(tauri::generate_handler![split_cmd::renamed_elsewhere]); }";
        let commands = read_commands(source, load)?;
        assert_eq!(summary(&commands), vec![("beta_two", true)]);
        Ok(())
    }

    #[test]
    fn internal_without_a_spec_name_is_an_error() {
        let source = "fn main() { x(tauri::generate_handler![m::a]); }";
        let result = read_commands(source, |_| Ok("/// @internal\npub fn a() {}".to_owned()));
        assert!(matches!(result, Err(e) if e.contains("must name the e2e spec")));
    }

    #[test]
    fn a_word_that_only_starts_with_internal_is_not_the_directive() -> Result<(), String> {
        let source = "fn main() { x(tauri::generate_handler![m::a]); }";
        let commands = read_commands(source, |_| {
            Ok("/// @internally used\npub fn a() {}".to_owned())
        })?;
        assert_eq!(summary(&commands), vec![("a", false)]);
        Ok(())
    }

    #[test]
    fn a_cfg_other_than_the_e2e_feature_is_an_error() {
        let source = MAIN.replace(r#"feature = "e2e""#, r#"target_os = "macos""#);
        let result = read_commands(&source, load);
        assert!(matches!(result, Err(e) if e.contains("only #[cfg(feature = \"e2e\")]")));
    }

    #[test]
    fn a_missing_handler_list_is_an_error() {
        let result = read_commands("fn main() {}", load);
        assert!(matches!(result, Err(e) if e.contains("exactly one generate_handler!")));
    }

    #[test]
    fn a_command_listed_twice_is_an_error() {
        let source = MAIN.replace("local_command,", "local_command, local_command,");
        let result = read_commands(&source, load);
        assert!(matches!(result, Err(e) if e.contains("listed twice")));
    }

    #[test]
    fn a_function_missing_from_its_module_is_an_error() {
        let result = read_commands(MAIN, |_| Ok(String::new()));
        assert!(matches!(result, Err(e) if e.contains("cannot find the command")));
    }

    #[test]
    fn a_reexport_cycle_is_an_error() {
        let source = "fn main() { x(tauri::generate_handler![a::f]); }";
        let result = read_commands(source, |_| Ok("pub use self::f;".to_owned()));
        assert!(matches!(result, Err(e) if e.contains("cannot find the command")));
    }
}
