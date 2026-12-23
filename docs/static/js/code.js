// Makes commands and files look different. The prompts and line numbers come from CSS,
// so the copy button and a text selection leave them out.
const startOfLines = (code, marker) => {
    let previous = "";
    code.innerHTML = code.innerHTML
        .split("\n")
        .map((line) => {
            const start = marker(line, previous);
            previous = line;
            return start + line;
        })
        .join("\n");
};

for (const block of document.querySelectorAll(".code-block")) {
    const code = block.querySelector("code");

    if (block.dataset.lang === "sh") {
        startOfLines(code, (line, previous) => {
            const continues = previous.replace(/<[^>]*>/g, "").trimEnd().endsWith("\\");
            return `<span class="code-prompt${continues ? " is-more" : ""}"></span>`;
        });
        continue;
    }

    // A first line such as "# ksbh.yaml" is the name of the file.
    const name = code.textContent.match(/^(?:#|\/\/) (\S+\.\w+)\n/)?.[1];
    if (!name) continue;
    code.firstChild.remove();
    code.innerHTML = code.innerHTML.replace(/^\n/, "");
    block.classList.add("is-file");
    block.querySelector(".code-header").textContent = name;
    startOfLines(code, () => '<span class="code-line"></span>');
}
