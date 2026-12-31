"""Export the reviewed Markdown reference closure. Only the publisher needs Git."""
import io
from pathlib import Path
import posixpath
import re
import stat
import tempfile
import zipfile

if __package__:
    from . import check_boundary, check_skills as guides, skill_package as package
    from .delivery import git_output
else:
    import check_boundary
    import check_skills as guides
    import skill_package as package
    from delivery import git_output


def normalize(root, origin, text):
    # Historical snapshot still links to the FR8029D source before its relocation.
    old = "../../devices/firmware/fr8029d-bringup/src/cold_radio.rs"
    new = "../../devices/chips/freqchip/fr802x/fr8029d/src/radio/cold.rs"
    if (origin == "crates/moteframe-storage/storage-config-snapshot.md"
            and not (root / origin).parent.joinpath(old).exists()):
        return text.replace(f"]({old})", f"]({new})")
    return text


def rewrite(root, origin, content, output, pending, tracked):
    """Queue referenced files, changing visible destinations only."""
    text = normalize(root, origin, content.decode("utf-8"))
    source = root / origin
    visible = guides.check_links(root, source, text)
    replacements = {}
    for ref in set(re.findall(r"\]\(([^)]*)\)", visible)):
        if ref.startswith(("https://", "#")):
            continue
        name, sep, anchor = ref.partition("#")
        target = guides.local(root, source.parent, name)
        path = target.relative_to(root).as_posix()
        if target.is_dir():
            members = {p for p in tracked if p.startswith(path + "/")}
            if not members:
                raise ValueError("empty reference directory")
            pending.update(members)
        else:
            pending.add(path)
        relative = posixpath.relpath(package.reference(path), posixpath.dirname(output))
        moved = relative + ("/" if name.endswith("/") else "") + sep + anchor
        if moved != ref:
            token = f"]({ref})"
            if text.count(token) != visible.count(token):
                raise ValueError("ambiguous example and link")
            replacements[token] = f"]({moved})"
    text = re.sub(r"\]\([^)]*\)", lambda match: replacements.get(match[0], match[0]), text)
    if text.encode() == content and not output.startswith("skills/"):
        return content
    notice = ("> MoteFrame distribution copy with adapted references. "
              "Run framework commands only in a separate matching checkout.\n\n")
    if origin.startswith(guides.GUIDES + "/"):
        front, marker, rest = text.partition("\n---\n")
        if not marker:
            raise ValueError("missing guide header")
        text = front + marker + "\n" + notice + rest.lstrip("\n")
    else:
        text = notice + text
    return text.encode()


def collect(root, lock):
    entries = git_output(root, "ls-tree", "-rz", "--name-only", lock["revision"], text=False)
    tracked = set(entries.decode().rstrip("\0").split("\0"))
    payload = {"skills.lock": package.encode(lock)}
    pending = set(package.REQUIRED)
    active = {f"{guides.GUIDES}/{name}/SKILL.md" for name in lock["skills"]}
    pending.update(active)
    sources = {}
    while pending:
        origin = pending.pop()
        if origin in sources:
            continue
        if (origin not in tracked or not check_boundary.allowed(origin)
                or Path(origin).suffix.lower() in check_boundary.BINARY_SUFFIXES):
            raise ValueError(f"unreviewed reference: {origin}")
        raw = guides.local(root, root, origin).read_bytes()
        sources[origin] = package.digest(raw)
        outputs = [package.reference(origin)]
        if origin in active:
            outputs.append(origin.removeprefix(".agents/"))
        for output in outputs:
            if output in payload:
                raise ValueError("reference path collision")
            payload[output] = (rewrite(root, origin, raw, output, pending, tracked)
                               if origin.endswith(".md") else raw)
    payload[package.MANIFEST] = package.encode(package.metadata(lock, sources, payload, guides.REFERENCE))
    return payload


def build(root, lock, output):
    payload = collect(root, lock)
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w") as archive:
        for name, data in sorted(payload.items()):
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = (stat.S_IFREG | 0o644) << 16
            archive.writestr(info, data)
    raw = stream.getvalue()
    checksum = package.digest(raw)
    # Verify exactly what a detached recipient will install, including passive guides.
    with tempfile.TemporaryDirectory() as tmp:
        product = Path(tmp).resolve()
        files, names = package.validate(raw, checksum, lock["revision"])
        package.apply(product, files, names, install=True)
        for name, body in files.items():
            if name.endswith(".md"):
                guides.check_links(product, product / ".agents" / name, body.decode())
    with output.open("xb") as dest:
        dest.write(raw)
    return checksum
