import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import {
  resolvePublicVersion,
  verifyInstallerVersionLinks,
  verifyReadmeVersionLinks,
  verifySiteVersionLinks,
} from "./verify-site-checks.mjs";

const makeDocsDir = (t, files = [], dirs = []) => {
  const docsDir = fs.mkdtempSync(path.join(os.tmpdir(), "audtato-verify-docs-"));
  t.after(() => fs.rmSync(docsDir, { recursive: true, force: true }));
  for (const name of files) {
    fs.writeFileSync(path.join(docsDir, name), `# ${name}\n`, "utf8");
  }
  for (const name of dirs) {
    fs.mkdirSync(path.join(docsDir, name));
  }
  return docsDir;
};

const unreleasedRoadmap = (version) =>
  `# Roadmap\n\n## In progress\n\n- **v${version} (unreleased):** work\n\n## Done\n`;

const releasedRoadmap = "# Roadmap\n\n## Done\n\n- **v1.2.3:** shipped\n";

const makeSiteHtml = (version) =>
  [
    `<span id="version">v${version}</span>`,
    `releases/download/v${version}/AudTato-Setup-${version}-x64.exe`,
    `releases/download/v${version}/AudTato-${version}-win64-portable.zip`,
    `releases/download/v${version}/SHA256SUMS.txt`,
    `releases/download/v${version}/audtato.exe`,
  ].join("\n");

const makeReadme = (version) =>
  [
    `https://img.shields.io/badge/release-v${version}-blue`,
    `releases/download/v${version}/AudTato-Setup-${version}-x64.exe`,
    `releases/download/v${version}/AudTato-${version}-win64-portable.zip`,
    `releases/download/v${version}/audtato.exe`,
  ].join("\n");

const makeInstallerFiles = (cargoVersion, publicVersion) => ({
  innoIss: `#define MyAppVersion "${cargoVersion}"\n`,
  installPs1: `New-ItemProperty -Name DisplayVersion -Value '${cargoVersion}'\n`,
  installerReadme: [
    `Download AudTato-Setup-${publicVersion}-x64.exe`,
    `https://github.com/Ry0x7/AudTato/releases/tag/v${publicVersion}`,
    `dist\\AudTato-Setup-${cargoVersion}-x64.exe`,
  ].join("\n"),
});

test("uses latest release notes for public downloads when Cargo version is unreleased", (t) => {
  const docsDir = makeDocsDir(t, ["RELEASE_NOTES_v1.2.3.md"]);
  const resolved = resolvePublicVersion({
    cargoVersion: "1.3.0",
    roadmapText: unreleasedRoadmap("1.3.0"),
    docsDir,
  });

  assert.equal(resolved.cargoVersion, "1.3.0");
  assert.equal(resolved.publicVersion, "1.2.3");
  assert.equal(resolved.isUnreleased, true);
  assert.match(resolved.sourceLabel, /RELEASE_NOTES_v1\.2\.3\.md/);

  assert.doesNotThrow(() => verifySiteVersionLinks(makeSiteHtml("1.2.3"), resolved));
  assert.doesNotThrow(() => verifyReadmeVersionLinks(makeReadme("1.2.3"), resolved));
  assert.doesNotThrow(() =>
    verifyInstallerVersionLinks(makeInstallerFiles("1.3.0", "1.2.3"), resolved),
  );
});

test("uses Cargo version strictly when not marked unreleased", (t) => {
  const withNotes = makeDocsDir(t, ["RELEASE_NOTES_v1.3.0.md"]);
  const resolvedWithNotes = resolvePublicVersion({
    cargoVersion: "1.3.0",
    roadmapText: releasedRoadmap,
    docsDir: withNotes,
  });
  assert.equal(resolvedWithNotes.publicVersion, "1.3.0");
  assert.equal(resolvedWithNotes.isUnreleased, false);
  assert.equal(resolvedWithNotes.sourceLabel, "Cargo.toml");

  const emptyDocs = makeDocsDir(t);
  const resolvedWithoutNotes = resolvePublicVersion({
    cargoVersion: "1.3.0",
    roadmapText: releasedRoadmap,
    docsDir: emptyDocs,
  });
  assert.equal(resolvedWithoutNotes.publicVersion, "1.3.0");
  assert.equal(resolvedWithoutNotes.isUnreleased, false);
  assert.doesNotThrow(() =>
    verifySiteVersionLinks(makeSiteHtml("1.3.0"), resolvedWithNotes),
  );
  assert.doesNotThrow(() =>
    verifyInstallerVersionLinks(makeInstallerFiles("1.3.0", "1.3.0"), resolvedWithNotes),
  );
});

test("selects highest numeric semver release notes when unreleased", (t) => {
  const docsDir = makeDocsDir(t, ["RELEASE_NOTES_v1.2.3.md", "RELEASE_NOTES_v1.2.10.md"]);
  const resolved = resolvePublicVersion({
    cargoVersion: "1.3.0",
    roadmapText: unreleasedRoadmap("1.3.0"),
    docsDir,
  });
  assert.equal(resolved.publicVersion, "1.2.10");

  assert.throws(
    () => verifySiteVersionLinks(makeSiteHtml("1.2.3"), resolved),
    /v1\.2\.10/,
  );
  assert.doesNotThrow(() => verifySiteVersionLinks(makeSiteHtml("1.2.10"), resolved));
});

test("requires unreleased marker under ROADMAP ## In progress for the exact Cargo version", (t) => {
  const docsDir = makeDocsDir(t, ["RELEASE_NOTES_v1.2.3.md"]);
  const wrongSection = "# Roadmap\n\n## Done\n\n- **v1.3.0 (unreleased):** moved\n";
  assert.equal(
    resolvePublicVersion({
      cargoVersion: "1.3.0",
      roadmapText: wrongSection,
      docsDir,
    }).publicVersion,
    "1.3.0",
  );

  assert.equal(
    resolvePublicVersion({
      cargoVersion: "1.3.0",
      roadmapText: unreleasedRoadmap("1.3.1"),
      docsDir,
    }).publicVersion,
    "1.3.0",
  );
});

test("rejects malformed Cargo version", (t) => {
  const docsDir = makeDocsDir(t, ["RELEASE_NOTES_v1.2.3.md"]);
  for (const bad of ["1.3", "01.3.0", "1.3.0-rc.1"]) {
    assert.throws(
      () =>
        resolvePublicVersion({
          cargoVersion: bad,
          roadmapText: unreleasedRoadmap(bad),
          docsDir,
        }),
      /strict major\.minor\.patch semver/,
    );
  }
});

test("rejects missing docs dir or missing release notes when unreleased", (t) => {
  const missingDir = path.join(os.tmpdir(), `audtato-missing-docs-${process.pid}-${Date.now()}`);
  assert.throws(
    () =>
      resolvePublicVersion({
        cargoVersion: "1.3.0",
        roadmapText: unreleasedRoadmap("1.3.0"),
        docsDir: missingDir,
      }),
    /docs\/ directory must exist/,
  );

  const emptyDocs = makeDocsDir(t);
  assert.throws(
    () =>
      resolvePublicVersion({
        cargoVersion: "1.3.0",
        roadmapText: unreleasedRoadmap("1.3.0"),
        docsDir: emptyDocs,
      }),
    /at least one RELEASE_NOTES_v/,
  );
});

test("rejects malformed or non-file release notes entries", (t) => {
  for (const badName of [
    "RELEASE_NOTES_v1.2.bad.md",
    "RELEASE_NOTES_v1.02.3.md",
    "RELEASE_NOTES_V1.2.4.md",
  ]) {
    const docsDir = makeDocsDir(t, [badName]);
    assert.throws(
      () =>
        resolvePublicVersion({
          cargoVersion: "1.3.0",
          roadmapText: unreleasedRoadmap("1.3.0"),
          docsDir,
        }),
      /Malformed release notes|strict major\.minor\.patch semver/,
    );
  }

  const dirEntryDocs = makeDocsDir(t, [], ["RELEASE_NOTES_v1.2.3.md"]);
  assert.throws(
    () =>
      resolvePublicVersion({
        cargoVersion: "1.3.0",
        roadmapText: unreleasedRoadmap("1.3.0"),
        docsDir: dirEntryDocs,
      }),
    /must be a regular file/,
  );
});

test("rejects release notes equal to or newer than unreleased Cargo version, or newer than released", (t) => {
  for (const version of ["1.3.0", "2.0.0"]) {
    const docsDir = makeDocsDir(t, [`RELEASE_NOTES_v${version}.md`]);
    assert.throws(
      () =>
        resolvePublicVersion({
          cargoVersion: "1.3.0",
          roadmapText: unreleasedRoadmap("1.3.0"),
          docsDir,
        }),
      /must be older than unreleased Cargo\.toml version 1\.3\.0/,
    );
  }

  const newerReleasedDocs = makeDocsDir(t, ["RELEASE_NOTES_v2.0.0.md"]);
  assert.throws(
    () =>
      resolvePublicVersion({
        cargoVersion: "1.3.0",
        roadmapText: releasedRoadmap,
        docsDir: newerReleasedDocs,
      }),
    /must not be newer than Cargo\.toml version 1\.3\.0/,
  );
});

test("rejects leaked unreleased version in site HTML", () => {
  const expected = {
    publicVersion: "1.2.3",
    sourceLabel: "docs/RELEASE_NOTES_v1.2.3.md",
  };
  assert.throws(
    () =>
      verifySiteVersionLinks(
        makeSiteHtml("1.2.3").replace("v1.2.3</span>", "v1.3.0</span>"),
        expected,
      ),
    /expected public download version v1\.2\.3/,
  );
  assert.throws(
    () => verifySiteVersionLinks(`${makeSiteHtml("1.2.3")}\n<p>1.3.0</p>`, expected),
    /must not mention another version/,
  );
});

test("rejects mismatched README badge and download links", () => {
  const expected = { publicVersion: "1.2.3" };
  assert.throws(
    () =>
      verifyReadmeVersionLinks(
        makeReadme("1.2.3").replace("badge/release-v1.2.3-", "badge/release-v1.3.0-"),
        expected,
      ),
    /README\.md release badge must match v1\.2\.3/,
  );
  assert.throws(
    () =>
      verifyReadmeVersionLinks(
        makeReadme("1.2.3").replace("v1.2.3/audtato.exe", "v1.2.2/audtato.exe"),
        expected,
      ),
    /README\.md must reference v1\.2\.3\/audtato\.exe/,
  );
  assert.throws(
    () =>
      verifyReadmeVersionLinks(
        makeReadme("1.2.3").replace("AudTato-1.2.3-win64-portable.zip", "AudTato-1.3.0-win64-portable.zip"),
        expected,
      ),
    /AudTato-1\.2\.3-win64-portable\.zip/,
  );
});

test("keeps installer source build pinned to Cargo and public download pinned to release", () => {
  const expected = { cargoVersion: "1.3.0", publicVersion: "1.2.3" };
  const base = makeInstallerFiles("1.3.0", "1.2.3");

  assert.throws(() =>
    verifyInstallerVersionLinks(
      { ...base, innoIss: '#define MyAppVersion "1.2.3"\n' },
      expected,
    ),
  );
  assert.throws(() =>
    verifyInstallerVersionLinks(
      { ...base, installPs1: "DisplayVersion -Value '1.2.3'\n" },
      expected,
    ),
  );
  assert.throws(
    () =>
      verifyInstallerVersionLinks(
        {
          ...base,
          installerReadme: base.installerReadme.replaceAll("1.3.0", "1.2.3"),
        },
        expected,
      ),
    /source build AudTato-Setup-1\.3\.0-x64\.exe/,
  );
  assert.throws(
    () =>
      verifyInstallerVersionLinks(
        {
          ...base,
          installerReadme: base.installerReadme.replace(
            "releases/tag/v1.2.3",
            "releases/tag/v1.3.0",
          ),
        },
        expected,
      ),
    /public release tag v1\.2\.3/,
  );
  assert.throws(
    () =>
      verifyInstallerVersionLinks(
        {
          ...base,
          installerReadme: base.installerReadme.replace(
            "releases/tag/v1.2.3",
            "releases/tag/v1.2.3.1",
          ),
        },
        expected,
      ),
    /public release tag v1\.2\.3/,
  );
  assert.throws(
    () =>
      verifyInstallerVersionLinks(
        {
          ...base,
          installerReadme: base.installerReadme.replace(
            "Download AudTato-Setup-1.2.3-x64.exe",
            "Download AudTato-Setup-1.2.2-x64.exe",
          ),
        },
        expected,
      ),
    /public download AudTato-Setup-1\.2\.3-x64\.exe/,
  );
});
