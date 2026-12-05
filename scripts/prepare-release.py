"""Reconcile the release preparation PR and publish its exact merge commit."""

from datetime import date, datetime
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
from urllib.parse import urlencode
from zoneinfo import ZoneInfo


BRANCH = "automation/release"
BOT = "github-actions[bot]"
BOT_EMAIL = "41898282+github-actions[bot]@users.noreply.github.com"
SUBJECT = "chore: Prepare the next release"
FILES = ("Cargo.toml", "Cargo.lock", "CHANGELOG.md")
LABELS = {"release:none": 0, "release:patch": 1, "release:minor": 2}
VERSION = r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"


def git(*args):
    return subprocess.check_output(["git", *args]).decode().strip()


def file_at(commit, path):
    return subprocess.check_output(["git", "show", f"{commit}:{path}"])


def api(repo, endpoint, *, params=None, paginate=False, data=None):
    url = f"repos/{repo}/{endpoint}"
    if params:
        url += "?" + urlencode(params)
    args = ["gh", "api", url]
    if paginate:
        args += ["--paginate", "--slurp"]
    body = None
    if data is not None:
        args += ["--method", "POST", "--input", "-"]
        body = json.dumps(data).encode()
    return json.loads(subprocess.check_output(args, input=body))


def records(repo, endpoint, **params):
    pages = api(repo, endpoint, params={**params, "per_page": 100}, paginate=True)
    return [item for page in pages for item in page]


def workspace_version(manifest):
    return tomllib.loads(manifest.decode())["workspace"]["package"]["version"]


def next_version(version, bump):
    match = re.fullmatch(VERSION, version)
    if not match or match[1] != "0":
        raise ValueError(f"Automatic versioning requires a stable 0.x version, got {version}")
    _, minor, patch = map(int, match.groups())
    if bump == LABELS["release:minor"]:
        return f"0.{minor + 1}.0"
    if bump == LABELS["release:patch"]:
        return f"0.{minor}.{patch + 1}"
    return None


def is_preparation(pr, repo):
    return (
        pr["user"]["login"] == BOT
        and pr["base"]["ref"] == "main"
        and pr["head"]["ref"] == BRANCH
        and (pr["head"]["repo"] or {}).get("full_name") == repo
    )


def release_bump(prs, repo):
    bump = 0
    for pr in prs:
        labels = [label["name"] for label in pr["labels"] if label["name"].lower().startswith("release:")]
        if len(labels) != 1 or labels[0] not in LABELS:
            raise ValueError(f"PR #{pr['number']} needs exactly one valid release:* label, got {labels}")
        current = LABELS[labels[0]]
        if is_preparation(pr, repo) and current:
            raise ValueError(f"Release preparation PR #{pr['number']} must use release:none")
        bump = max(bump, current)
    return bump


def bump_manifest(manifest, version):
    section = re.search(rb"(?ms)^\[workspace\.package\][ \t]*\r?\n(.*?)(?=^[ \t]*\[|\Z)", manifest)
    if not section:
        raise ValueError("Could not find [workspace.package] in Cargo.toml")
    updated, count = re.subn(
        rb'(?m)^(version[ \t]*=[ \t]*")[^"]+(")',
        lambda match: match[1] + version.encode() + match[2],
        section[1],
    )
    output = manifest[:section.start(1)] + updated + manifest[section.end(1):]
    if count != 1 or workspace_version(output) != version:
        raise ValueError("Could not update exactly one workspace.package.version")
    return output


def release_date(changelog, version):
    matches = re.findall(fr"^## \[{re.escape(version)}\] - (\d{{4}}-\d{{2}}-\d{{2}})\r?$".encode(), changelog, re.M)
    if len(matches) != 1:
        return None
    return date.fromisoformat(matches[0].decode())


def finalize_changelog(changelog, version, day):
    headings = list(re.finditer(rb"(?m)^## \[Unreleased\][ \t]*(\r?\n)", changelog))
    if len(headings) != 1:
        raise ValueError("CHANGELOG.md needs exactly one '## [Unreleased]' heading")
    if re.search(fr"^## \[{re.escape(version)}\]".encode(), changelog, re.M):
        raise ValueError(f"CHANGELOG.md already has a heading for {version}")
    heading = headings[0]
    body = changelog[heading.end():]
    next_section = re.search(rb"(?m)^(?:## |\[[^\]\n]+\]:)", body)
    notes = body[:next_section.start()] if next_section else body
    if not notes.strip():
        raise ValueError("CHANGELOG.md has no release notes under [Unreleased]")
    newline = heading[1]
    title = f"## [{version}] - {day.isoformat()}".encode()
    return changelog[:heading.end()] + newline + title + newline + body


def prepare_files(version, day):
    manifest, _, changelog = map(Path, FILES)
    manifest.write_bytes(bump_manifest(manifest.read_bytes(), version))
    changelog.write_bytes(finalize_changelog(changelog.read_bytes(), version, day))
    subprocess.run(["cargo", "update", "--workspace"], check=True)
    subprocess.run(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
                   stdout=subprocess.DEVNULL, check=True)


def merged_prs(repo, history):
    pulls = []
    for sha in history:
        for pr in records(repo, f"commits/{sha}/pulls"):
            if pr["merged_at"] and pr["base"]["ref"] == "main" and pr["merge_commit_sha"] == sha:
                pulls.append(pr)
    return pulls


def published_tags(repo):
    return {release["tag_name"] for release in records(repo, "releases")
            if not release["draft"] and not release["prerelease"]}


def stable_tags():
    tags = {}
    for tag in git("tag", "--list", "v[0-9]*").splitlines():
        if re.fullmatch("v" + VERSION, tag):
            tags[tag] = git("rev-parse", f"refs/tags/{tag}^{{}}")
    return tags


def published_baseline(history, tags, published):
    by_commit = {}
    for tag, sha in tags.items():
        if tag in published:
            by_commit.setdefault(sha, []).append(tag)
    for index, sha in enumerate(history):
        if sha in by_commit:
            versions = by_commit[sha]
            if len(versions) != 1:
                raise ValueError(f"Multiple published stable tags at {sha}: {versions}")
            return versions[0][1:], index
    raise ValueError("No published stable version tag on the first-parent history of main")


def changed_files(parent, commit):
    paths = git("diff", "--name-only", "-z", parent, commit)
    return set(paths.rstrip("\0").split("\0")) if paths else set()


def ensure_tag(tag, sha):
    ref = f"refs/tags/{tag}"
    branch = f"refs/heads/{tag}"
    result = git("ls-remote", "origin", ref, f"{ref}^{{}}", branch)
    refs = {name: commit for commit, name in (line.split("\t") for line in result.splitlines())}
    if branch in refs:
        raise ValueError(f"A branch named {tag} would make the CI ref ambiguous")
    remote_sha = refs.get(f"{ref}^{{}}", refs.get(ref))
    if remote_sha == sha:
        return
    if remote_sha:
        raise ValueError(f"{tag} points to {remote_sha}, expected {sha}")
    git("push", "origin", f"{sha}:{ref}")


def dispatch_ci(repo, tag, sha):
    pages = api(repo, "actions/workflows/ci.yml/runs", paginate=True,
                params={"branch": tag, "head_sha": sha, "per_page": 100})
    existing = [run for page in pages for run in page["workflow_runs"]
                if (run["head_branch"], run["head_sha"]) == (tag, sha)
                and run["event"] in {"push", "workflow_dispatch"}
                and (run["status"] != "completed" or run["conclusion"] == "success")]
    if existing:
        print(f"CI for {tag} already exists: {existing[0]['html_url']}")
    else:
        subprocess.run(["gh", "workflow", "run", "ci.yml", "--repo", repo, "--ref", tag], check=True)


def promote(repo, history, prs, baseline, version):
    pr = next((pr for pr in prs if is_preparation(pr, repo)), None)
    if pr is None:
        raise ValueError(f"Workspace version {version} requires a merged release preparation PR")
    sha = pr["merge_commit_sha"]
    parent = git("rev-parse", f"{sha}^")
    if workspace_version(file_at(parent, "Cargo.toml")) != baseline:
        raise ValueError(f"PR #{pr['number']} must start from the published version {baseline}")
    earlier = set(history[history.index(sha) + 1:])
    earlier_prs = [other for other in prs if other["merge_commit_sha"] in earlier]
    expected = next_version(baseline, release_bump(earlier_prs, repo))
    if version != expected or workspace_version(file_at(sha, "Cargo.toml")) != version:
        raise ValueError(f"PR #{pr['number']} released {version}, expected {expected} from its first parent")
    if changed_files(parent, sha) != set(FILES):
        raise ValueError(f"PR #{pr['number']} must only change {', '.join(FILES)}")
    day = release_date(file_at(sha, "CHANGELOG.md"), version)
    if not day:
        raise ValueError(f"PR #{pr['number']} has no unique dated heading for {version}")

    git("checkout", "--detach", parent)
    prepare_files(version, day)
    for path in FILES:
        if Path(path).read_bytes() != file_at(sha, path):
            raise ValueError(f"PR #{pr['number']} is stale: {path} differs from its first parent's release data")

    tag = f"v{version}"
    subprocess.run(["bash", "scripts/package.sh", "--validate"], check=True,
                   env={**os.environ, "REF_TYPE": "tag", "REF_NAME": tag})
    print(f"Validated {tag} at release preparation merge {sha}", flush=True)
    ensure_tag(tag, sha)
    dispatch_ci(repo, tag, sha)


def open_preparation(repo):
    prs = records(repo, "pulls", state="open", head=f"{repo.split('/')[0]}:{BRANCH}")
    if not prs:
        return None
    if len(prs) != 1 or not is_preparation(prs[0], repo):
        raise ValueError(f"The reserved branch {BRANCH} has an unexpected open PR")
    return prs[0]


def set_label(repo, pr):
    release_labels = [label["name"] for label in pr["labels"] if label["name"].lower().startswith("release:")]
    if not release_labels:
        api(repo, f"issues/{pr['number']}/labels", data={"labels": ["release:none"]})
    elif release_labels != ["release:none"]:
        raise ValueError(f"Release preparation PR #{pr['number']} needs exactly release:none")


def prepare(repo, version, tags):
    pr = open_preparation(repo)
    if version is None:
        if pr:
            subprocess.run(["gh", "pr", "close", str(pr["number"]), "--repo", repo], check=True)
        print("No merged PR requires a release")
        return
    if f"v{version}" in tags:
        raise ValueError(f"Tag v{version} already exists without a matching publication")

    ref = f"refs/heads/{BRANCH}"
    tracked_ref = f"refs/remotes/origin/{BRANCH}"
    previous = git("for-each-ref", "--format=%(objectname)", tracked_ref)
    if pr and previous != pr["head"]["sha"]:
        raise ValueError(f"Release preparation PR #{pr['number']} changed during reconciliation")
    if previous and not pr:
        # Recover when a branch push succeeded but PR creation did not.
        identity = git("show", "-s", "--format=%ae%n%s", previous).splitlines()
        if identity != [BOT_EMAIL, SUBJECT] or changed_files(f"{previous}^", previous) != set(FILES):
            raise ValueError(f"The reserved branch {BRANCH} has an unexpected head commit")

    day = release_date(file_at(previous, "CHANGELOG.md"), version) if previous else None
    prepare_files(version, day or datetime.now(ZoneInfo("Asia/Seoul")).date())
    if not previous or any(Path(path).read_bytes() != file_at(previous, path) for path in FILES):
        git("add", "--", *FILES)
        git("-c", f"user.name={BOT}", "-c", f"user.email={BOT_EMAIL}", "commit", "-m", SUBJECT)
        git("push", f"--force-with-lease={ref}:{previous}", "origin", f"HEAD:{ref}")
    if not pr:
        pr = api(repo, "pulls", data={
            "title": "다음 버전 릴리스 준비",
            "body": "병합된 PR의 릴리스 라벨에 따라 Cargo 버전을 올리고 변경 기록을 정리합니다.\n\n"
                    "**Approve workflows to run**을 선택해 검사를 시작하세요. "
                    "병합하면 이 PR의 병합 커밋을 태그하고 태그 CI에서 패키지를 공개합니다.\n\n"
                    "준비 커밋의 날짜는 한국 표준시를 기준으로 기록합니다.",
            "base": "main",
            "head": BRANCH,
        })
    set_label(repo, pr)
    print(f"Review {pr['html_url']}")


def reconcile(repo):
    history = git("rev-list", "--first-parent", "HEAD").splitlines()
    tags = stable_tags()
    baseline, index = published_baseline(history, tags, published_tags(repo))
    if workspace_version(file_at(history[index], "Cargo.toml")) != baseline:
        raise ValueError(f"Published tag v{baseline} does not match its workspace version")
    unreleased = history[:index]
    prs = merged_prs(repo, unreleased)
    bump = release_bump(prs, repo)
    version = workspace_version(Path("Cargo.toml").read_bytes())
    if version == baseline:
        prepare(repo, next_version(baseline, bump), tags)
    else:
        promote(repo, unreleased, prs, baseline, version)


def main():
    try:
        reconcile(os.environ["GITHUB_REPOSITORY"])
    except (ValueError, KeyError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Release preparation failed: {error}") from None


if __name__ == "__main__":
    main()
