"""Junta as licenças de tudo o que vai dentro do programa num texto só.

    python instalador/licencas.py saida.txt

As bibliotecas pedem que o aviso delas acompanhe o programa distribuído.
"""
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAMES = ("license", "licence", "copying", "notice", "unlicense")
COMMAND = "cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc"

# O texto da licença MIT, para quem só diz no pacote que a usa.
MIT = """MIT License

Copyright (c) {authors}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def used(data):
    """Os pacotes que entram no programa, sem os que só ajudam a compilar ou testar."""
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    packages = {package["id"]: package for package in data["packages"]}
    left = [id for id, package in packages.items() if package["name"] == "revesso"]
    seen = set()
    while left:
        id = left.pop()
        if id not in seen:
            seen.add(id)
            left += [
                dep["pkg"]
                for dep in nodes[id]["deps"]
                if any(kind["kind"] is None for kind in dep["dep_kinds"])
            ]
    found = [packages[id] for id in seen if packages[id]["source"]]
    return sorted(found, key=lambda package: (package["name"], package["version"]))


def texts(package):
    folder = Path(package["manifest_path"]).parent
    files = [path for path in folder.iterdir() if path.name.lower().startswith(NAMES)]
    if package["license_file"]:
        files.append(folder / package["license_file"])
    files = sorted({path.resolve() for path in files if path.is_file()})
    return [path.read_text(encoding="utf-8", errors="replace").strip() for path in files]


def missing(package, packages):
    """O texto de um pacote que não o traz: o de um irmão do mesmo repositório, ou o padrão."""
    for other in packages:
        if other["repository"] and other["repository"] == package["repository"]:
            if found := texts(other):
                return found
    license = package["license"] or ""
    if "MIT" in license:
        authors = ", ".join(package["authors"]) or f"os autores de {package['name']}"
        return [MIT.format(authors=authors)]
    if "Apache-2.0" in license:
        for other in packages:
            for text in texts(other):
                if "Apache License" in text[:200] and "END OF TERMS AND CONDITIONS" in text:
                    return [text]
    sys.exit(f"Falta o texto da licença de {package['name']} ({license}).")


def main():
    found = subprocess.run(COMMAND.split(), cwd=ROOT, capture_output=True, check=True)
    packages = used(json.loads(found.stdout))
    known, order = {}, []
    for package in packages:
        name = f"{package['name']} {package['version']}"
        license = package["license"] or "no arquivo da licença"
        source = package["repository"] or f"https://crates.io/crates/{package['name']}"
        about = f"{name} ({license}) {source}"
        found = texts(package) or missing(package, packages)
        for text in found:
            if text not in known:
                known[text] = []
                order.append(text)
            known[text].append(about)
    fonts = (ROOT / "crates/app/assets/Inter-LICENSE.txt").read_text(encoding="utf-8")
    own = (ROOT / "LICENSE").read_text(encoding="utf-8")
    parts = [
        "Revesso\n\n" + own.strip(),
        "O Revesso usa o trabalho de outras pessoas. Estas são as licenças delas.",
        "Fonte Inter\n\n" + fonts.strip(),
        *("\n".join(known[text]) + "\n\n" + text for text in order),
    ]
    line = "\n\n" + "-" * 80 + "\n\n"
    # O Bloco de Notas de Windows mais antigos precisa do BOM para acertar os acentos.
    Path(sys.argv[1]).write_text(line.join(parts) + "\n", encoding="utf-8-sig")
    print(f"{len(packages)} bibliotecas, {len(order)} textos")


if __name__ == "__main__":
    main()
