"""Check repository-relative Markdown targets with the case and paths stored in Git."""
import argparse
import html
from io import BytesIO
import posixpath
from pathlib import Path
import re
import subprocess as sp
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]


def git(*args, **kwargs):
    return sp.check_output(['git', *args], cwd=ROOT, **kwargs)


def staged_files():
    # Read the index once. Object IDs keep spaces, tabs and non-ASCII names out
    # of the batch protocol and pin the exact staged version of each document.
    files, blobs = [], {}
    for item in git('ls-files', '--stage', '-z').split(b'\0')[:-1]:
        header, path = item.split(b'\t', 1)
        _, oid, stage = header.split()
        name = path.decode('utf8')
        if stage != b'0':
            raise SystemExit(f'Unmerged index entry: {name}')
        files.append(name)
        if name.lower().endswith('.md'):
            blobs[name] = oid
    stream = BytesIO(git('cat-file', '--batch', input=b''.join(oid + b'\n' for oid in blobs.values())))
    docs = {}
    for name, oid in blobs.items():
        actual, kind, size = stream.readline().split()
        data = stream.read(int(size))
        if actual != oid or kind != b'blob' or len(data) != int(size) or stream.read(1) != b'\n':
            raise SystemExit(f'Invalid staged document: {name}')
        docs[name] = data.decode('utf-8-sig')
    return files, docs


def markdown(text):
    # Skip examples containing links, but retain prose outside code blocks.
    fence = None
    for i, line in enumerate(text.splitlines(), 1):
        mark = re.match(r'^ {0,3}(\x60{3,}|~{3,})', line)
        if mark:
            if not fence:
                fence = mark[1]
            elif mark[1].startswith(fence):
                fence = None
            continue
        if not fence:
            yield i, line


def anchors(text):
    seen = set()
    for _, line in markdown(text):
        seen.update(re.findall(r'<(?:a|h[1-6])\s+(?:name|id)=["\x27]([^"\x27]+)', line, re.I))
        heading = re.match(r'^ {0,3}#{1,6}\s+(.+)', line)
        if heading:
            title = re.sub(r'\[([^\]]+)\]\([^)]+\)', r'\1', heading[1])
            title = re.sub(r'<[^>]+>', '', title).strip().rstrip('#').strip()
            slug = re.sub(r'[^\w\- ]', '', html.unescape(title).lower()).replace(' ', '-')
            value = slug
            serial = 0
            while value in seen:
                serial += 1
                value = f'{slug}-{serial}'
            seen.add(value)
    return seen


def links(text):
    for i, line in markdown(text):
        line = re.sub(r'\x60[^\x60]*\x60', '', line)
        for m in re.finditer(r'\]\(\s*(?:<([^>]+)>|([^\s()]+(?:\([^\s()]*\)[^\s()]*)*))'
                             r'(?:\s+"[^"]*")?\s*\)|(?:href|src)="([^"]+)"|'
                             r'^ {0,3}\[[^\]]+\]:\s*<?([^>\s]+)', line):
            yield i, next(v for v in m.groups() if v)


def check(files, docs):
    targets = set(files)
    for name in files:
        path = posixpath.dirname(name)
        while path and path not in targets:
            targets.add(path)
            path = posixpath.dirname(path)
    ids = {n: anchors(s) for n, s in docs.items()}
    count = 0
    issues = []
    for name, text in docs.items():
        for line, link in links(text):
            url = urlsplit(link)
            if url.netloc or url.scheme in ('https', 'http', 'mailto', 'tel'):
                continue
            path = unquote(url.path)
            target = posixpath.normpath(posixpath.join(posixpath.dirname(name), path)) if path else name
            count += 1
            if url.scheme or target not in targets and target != '.':
                issues.append(f'{name}:{line} missing file: {link}')
            elif url.fragment and target in ids and unquote(url.fragment) not in ids[target]:
                issues.append(f'{name}:{line} missing heading: {link}')
    return count, issues


def main():
    p = argparse.ArgumentParser(description=__doc__)
    source = p.add_mutually_exclusive_group()
    source.add_argument('--staged', action='store_true', help='Check the Git index, excluding other local edits')
    source.add_argument('--include-untracked', action='store_true', help='Check new local Markdown files too')
    args = p.parse_args()
    if args.staged:
        files, docs = staged_files()
    else:
        flags = ['--cached', '--others', '--exclude-standard'] if args.include_untracked else []
        files = git('ls-files', '-z', *flags).decode('utf8').split('\0')[:-1]
        files = [f for f in files if (ROOT / f).is_file()]
        base = ROOT.resolve()
        docs = {}
        for name in files:
            if not name.lower().endswith('.md'):
                continue
            path = ROOT / name
            if not path.resolve().is_relative_to(base):
                raise SystemExit(f'Markdown outside the repository: {name}')
            docs[name] = path.read_text(encoding='utf-8-sig')
    if not docs:
        raise SystemExit('No tracked Markdown files')
    if not args.staged and not args.include_untracked:
        # A personal draft may reference local evidence outside the index.
        # Only treat those paths as targets, never read their contents.
        files += git('ls-files', '--others', '--exclude-standard', '-z').decode('utf8').split('\0')[:-1]
    count, issues = check(files, docs)
    for message in issues:
        print(message)
    print(f'{len(docs)} documents, {count} local references, {len(issues)} issues')
    return int(bool(issues))


if __name__ == '__main__':
    raise SystemExit(main())
