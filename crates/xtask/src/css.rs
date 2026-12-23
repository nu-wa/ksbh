use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Regenerates both `style.css` files from `shared.css`, and copies the city animation into the docs.
pub fn run() -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(::std::path::Path::new(REPO_ROOT).join("docs"));
    let tailwind = "node_modules/.bin/tailwindcss";
    if !shell.path_exists(tailwind) {
        cmd!(shell, "npm install --no-audit --no-fund --no-package-lock").run()?;
    }
    for (input, output) in [
        (
            "../crates/ksbh-ui/static/css/shared.css",
            "../crates/ksbh-ui/static/css/style.css",
        ),
        ("css/base.css", "static/css/style.css"),
    ] {
        cmd!(shell, "{tailwind} -i {input} -o {output}").run()?;
    }
    shell.copy_file("../crates/ksbh-ui/static/js/city.js", "static/js/city.js")?;
    Ok(())
}
