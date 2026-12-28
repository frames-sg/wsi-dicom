import json
import re
import shutil
import subprocess
import tempfile
import tomllib
import unittest
from collections import Counter
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[1]
REGISTRY_SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
# A git source in Cargo.lock: the manifest's `rev` or `branch`, then the commit
# cargo locked. A branch source is as reproducible as a rev source because the
# lock pins the commit. Cargo percent-encodes slashes in branch names.
LOCKED_GIT_SOURCE = re.compile(
    r"git\+https://[^?#\s]+"
    r"\?(?:rev=(?P<rev>[0-9a-f]{40})|branch=(?:[A-Za-z0-9._/-]|%2F)+)"
    r"#(?P<commit>[0-9a-f]{40})"
)


def locked_git_commit(source):
    """The commit a Cargo.lock git source pins, or None if it pins none."""
    match = LOCKED_GIT_SOURCE.fullmatch(source or "")
    if match is None:
        return None
    if match["rev"] is not None and match["rev"] != match["commit"]:
        return None
    return match["commit"]


def load_toml(relative_path):
    return tomllib.loads((REPO_ROOT / relative_path).read_text(encoding="utf-8"))


def dependency_version(manifest, name):
    dependency = manifest["dependencies"][name]
    requirement = dependency if isinstance(dependency, str) else dependency["version"]
    requirement = requirement.lstrip("=~^<>")
    return tuple(map(int, requirement.split(".")))


def cargo_package(manifest_path, package_name):
    result = subprocess.run(
        [
            "cargo",
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
            str(REPO_ROOT / manifest_path),
        ],
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise AssertionError(f"cargo metadata failed: {result.stderr}")
    packages = [
        package
        for package in json.loads(result.stdout)["packages"]
        if package["name"] == package_name
    ]
    if len(packages) != 1:
        raise AssertionError(f"expected one {package_name} package, found {len(packages)}")
    return packages[0]


class DependencyTopologyTests(unittest.TestCase):
    def test_python_ci_runs_the_full_hermetic_suite_without_benchmark_or_manuscript_dependencies(self):
        workflow = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(
            encoding="utf-8"
        )
        self.assertIn("python -m unittest discover -s tests -v", workflow)
        self.assertNotIn("bench/requirements.txt", workflow)
        self.assertNotIn("docs/manuscript/", workflow)

    def test_ci_separates_source_topology_from_registry_package_gate(self):
        workflow = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(
            encoding="utf-8"
        )
        publish_workflow = (
            REPO_ROOT / ".github" / "workflows" / "publish.yml"
        ).read_text(encoding="utf-8")
        self.assertIn("dependency-topology:", workflow)
        self.assertIn("cargo metadata --locked --format-version 1", workflow)
        self.assertIn("cargo package --list", workflow)
        self.assertNotIn("cargo package --locked", workflow)
        self.assertIn("cargo package --locked", publish_workflow)
        self.assertIn(
            "python -m unittest discover -s tests -p 'test_dependency_topology.py'",
            workflow,
        )

    def test_ci_runs_a_workspace_wide_rustsec_scan(self):
        workflow = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(
            encoding="utf-8"
        )
        self.assertIn(
            "cargo install cargo-audit --locked --version 0.22.1",
            workflow,
        )
        self.assertIn(
            "cargo audit --file Cargo.lock "
            "--ignore RUSTSEC-2021-0153 --ignore RUSTSEC-2024-0436 "
            "--ignore RUSTSEC-2023-0071",
            workflow,
        )

    def test_crate_package_excludes_unpublished_publication_artifacts(self):
        result = subprocess.run(["cargo", "package", "--list", "--allow-dirty", "--offline"], cwd=REPO_ROOT, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        paths = result.stdout.splitlines()
        self.assertIn("src/lib.rs", paths)
        leaked = [path for path in paths if path.startswith(("docs/", "grant/")) or path == "figure1.pptx"]
        self.assertEqual(leaked, [], "unpublished artifacts must not enter the public crate archive")

    def test_direct_project_dependencies_use_crates_io(self):
        package = cargo_package("Cargo.toml", "wsi-dicom")
        project_dependencies = [
            dependency
            for dependency in package["dependencies"]
            if dependency["name"].startswith("j2k")
            or dependency["name"] in {"wsi-rs", "wsi-dicom-annotations", "wsi-dicom-core"}
        ]
        self.assertGreater(len(project_dependencies), 0)
        for dependency in project_dependencies:
            self.assertTrue(dependency["req"], dependency["name"])
            self.assertEqual(dependency["source"], REGISTRY_SOURCE, dependency["name"])

    def test_workspace_metadata_is_reproducible_without_siblings(self):
        with tempfile.TemporaryDirectory() as directory:
            clean_root = Path(directory) / "wsi-dicom"
            shutil.copytree(
                REPO_ROOT,
                clean_root,
                ignore=shutil.ignore_patterns(
                    ".git",
                    ".codex",
                    ".DS_Store",
                    ".local-docs",
                    ".venv*",
                    "__pycache__",
                    "generated",
                    "results",
                    "target",
                ),
            )
            result = subprocess.run(
                ["cargo", "metadata", "--locked", "--format-version", "1"],
                cwd=clean_root,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_fuzz_cargo_metadata_matches_root_first_party_sources(self):
        root_package = cargo_package("Cargo.toml", "wsi-dicom")
        root_dependencies = {
            dependency["name"]: dependency for dependency in root_package["dependencies"]
        }
        fuzz_package = cargo_package("fuzz/Cargo.toml", "wsi-dicom-fuzz")
        fuzz_dependencies = {
            dependency["name"]: dependency for dependency in fuzz_package["dependencies"]
        }
        self.assertEqual(
            fuzz_dependencies["wsi-rs"]["source"],
            root_dependencies["wsi-rs"]["source"],
        )
        self.assertEqual(
            fuzz_dependencies["wsi-rs"]["req"],
            root_dependencies["wsi-rs"]["req"],
        )
        self.assertIsNone(fuzz_dependencies["wsi-dicom"]["source"])
        self.assertEqual(
            Path(fuzz_dependencies["wsi-dicom"]["path"]).resolve(),
            REPO_ROOT.resolve(),
        )

    def test_locked_git_sources_must_pin_a_full_commit(self):
        commit = "49b513c9d31b46d9e52aca5afbd2a9aeeb567343"
        other = "97ca1b4656b3cedb2b80738af3bd21ccc1960f0c"
        repository = "git+https://github.com/frames-sg/j2k"
        for source in (
            f"{repository}?branch=main#{commit}",
            f"{repository}?branch=release/0.13#{commit}",
            f"{repository}?rev={commit}#{commit}",
        ):
            with self.subTest(source=source):
                self.assertEqual(locked_git_commit(source), commit)
        for source in (
            None,
            f"{repository}?branch=main",
            f"{repository}#{commit}",
            f"{repository}?branch=main#{commit[:8]}",
            f"{repository}?rev={commit}",
            f"{repository}?rev={commit}#{other}",
            f"{repository}?tag=v0.13.1#{commit}",
            f"{repository}?branch=main#{commit}&rev={commit}",
            f"git+http://github.com/frames-sg/j2k?branch=main#{commit}",
            REGISTRY_SOURCE,
        ):
            with self.subTest(source=source):
                self.assertIsNone(locked_git_commit(source))

    def test_root_and_fuzz_use_the_same_chrono_free_dicom_core(self):
        versions = set()
        for path in ("Cargo.lock", "fuzz/Cargo.lock"):
            with self.subTest(path=path):
                packages = load_toml(path)["package"]
                self.assertNotIn("chrono", {p["name"] for p in packages})
                self.assertEqual(
                    [p["name"] for p in packages if p["name"].startswith("dicom-")],
                    [],
                )
                self.assertFalse(any("dicom-rs" in p.get("source", "") for p in packages))
                cores = [p for p in packages if p["name"] == "wsi-dicom-core"]
                self.assertEqual(len(cores), 1, cores)
                core = cores[0]
                versions.add((core["version"], core.get("source"), core.get("checksum")))
                for name in ("wsi-dicom", "wsi-rs", "wsi-dicom-annotations"):
                    package, = (p for p in packages if p["name"] == name)
                    self.assertIn("wsi-dicom-core", package["dependencies"], name)
        self.assertEqual(len(versions), 1, versions)

    def test_lockfiles_match_the_manifest_j2k_family(self):
        manifest = load_toml("Cargo.toml")
        minimum_version = dependency_version(manifest, "j2k")
        minimum_wsi_version = dependency_version(manifest, "wsi-rs")
        minimum_annotations = dependency_version(manifest, "wsi-dicom-annotations")
        minimum_core = dependency_version(manifest, "wsi-dicom-core")
        for relative_path in ("Cargo.lock", "fuzz/Cargo.lock"):
            with self.subTest(lockfile=relative_path):
                packages = load_toml(relative_path)["package"]
                j2k_packages = [
                    package
                    for package in packages
                    if package["name"].startswith("j2k")
                ]
                for package in j2k_packages:
                    self.assertEqual(package["source"], REGISTRY_SOURCE)
                    self.assertRegex(package.get("checksum", ""), r"^[0-9a-f]{64}$")

                counts = Counter(package["name"] for package in j2k_packages)
                self.assertIn("j2k-core", counts)
                self.assertTrue(
                    all(count == 1 for count in counts.values()),
                    f"duplicate j2k package identities in {relative_path}: {counts}",
                )
                versions = {package["version"] for package in j2k_packages}
                self.assertEqual(
                    len(versions),
                    1,
                    f"mixed j2k release families in {relative_path}: {versions}",
                )
                major, minor, patch = map(int, next(iter(versions)).split("."))
                self.assertEqual((major, minor), minimum_version[:2])
                self.assertGreaterEqual((major, minor, patch), minimum_version)
                self.assertFalse(
                    any(package["name"].startswith("signinum") for package in packages)
                )
                for name, minimum in (
                    ("wsi-rs", minimum_wsi_version),
                    ("wsi-dicom-annotations", minimum_annotations),
                    ("wsi-dicom-core", minimum_core),
                    ("jxr", (0, 6, 1)),
                ):
                    matches = [p for p in packages if p["name"] == name]
                    self.assertEqual(len(matches), 1, name)
                    self.assertEqual(matches[0].get("source"), REGISTRY_SOURCE, name)
                    version = tuple(map(int, matches[0]["version"].split(".")))
                    self.assertEqual(version[:2], minimum[:2], name)
                    self.assertGreaterEqual(version, minimum, name)


if __name__ == "__main__":
    unittest.main()
