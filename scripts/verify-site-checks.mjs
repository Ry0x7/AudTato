import assert from "node:assert/strict";
import fs from "node:fs";

const SEMVER_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const parseSemver = (version, label) => {
  const match = version.match(SEMVER_RE);
  assert.ok(
    match,
    `${label} must use strict major.minor.patch semver (got "${version}")`,
  );
  return match.slice(1).map((part) => BigInt(part));
};

const compareSemver = (a, b) => {
  for (let i = 0; i < 3; i += 1) {
    if (a[i] !== b[i]) {
      return a[i] < b[i] ? -1 : 1;
    }
  }
  return 0;
};

export const isVersionMarkedUnreleased = (roadmapText, cargoVersion) => {
  const inProgressIdx = roadmapText.search(/^## In progress\s*$/m);
  if (inProgressIdx === -1) {
    return false;
  }
  const afterHeading = roadmapText
    .slice(inProgressIdx)
    .replace(/^## In progress[^\r\n]*\r?\n/, "");
  const nextHeadingIdx = afterHeading.search(/^## /m);
  const inProgressSection =
    nextHeadingIdx === -1 ? afterHeading : afterHeading.slice(0, nextHeadingIdx);
  return new RegExp(
    `^-\\s+\\*\\*v${escapeRegExp(cargoVersion)}\\s+\\(unreleased\\):\\*\\*`,
    "im",
  ).test(inProgressSection);
};

export const resolvePublicVersion = ({ cargoVersion, roadmapText, docsDir }) => {
  const cargoParts = parseSemver(cargoVersion, "Cargo.toml version");
  const isUnreleased = isVersionMarkedUnreleased(roadmapText, cargoVersion);
  const docsExists = fs.existsSync(docsDir);
  const releaseNotes = docsExists
    ? fs
        .readdirSync(docsDir, { withFileTypes: true })
        .filter((entry) => /^RELEASE_NOTES_v.*\.md$/i.test(entry.name))
    : [];

  if (isUnreleased) {
    assert.ok(
      docsExists,
      `docs/ directory must exist while Cargo.toml v${cargoVersion} is unreleased`,
    );
    assert.ok(
      releaseNotes.length > 0,
      `docs/ must contain at least one RELEASE_NOTES_v<major>.<minor>.<patch>.md while Cargo.toml v${cargoVersion} is unreleased`,
    );
  }

  const parsedReleases = releaseNotes.map((entry) => {
    assert.ok(entry.isFile(), `docs/${entry.name} must be a regular file`);
    const match = entry.name.match(/^RELEASE_NOTES_v(.+)\.md$/);
    assert.ok(match, `Malformed release notes filename: docs/${entry.name}`);
    return {
      name: entry.name,
      version: match[1],
      parts: parseSemver(match[1], `docs/${entry.name}`),
    };
  });

  if (parsedReleases.length === 0) {
    return { cargoVersion, publicVersion: cargoVersion, sourceLabel: "Cargo.toml", isUnreleased };
  }

  parsedReleases.sort((a, b) => compareSemver(b.parts, a.parts));
  const latest = parsedReleases[0];

  if (isUnreleased) {
    assert.ok(
      compareSemver(latest.parts, cargoParts) < 0,
      `Latest release notes docs/${latest.name} (${latest.version}) must be older than unreleased Cargo.toml version ${cargoVersion}`,
    );
    return {
      cargoVersion,
      publicVersion: latest.version,
      sourceLabel: `docs/${latest.name} (Cargo.toml v${cargoVersion} is unreleased)`,
      isUnreleased,
    };
  }

  assert.ok(
    compareSemver(latest.parts, cargoParts) <= 0,
    `Latest release notes docs/${latest.name} (${latest.version}) must not be newer than Cargo.toml version ${cargoVersion}`,
  );
  return { cargoVersion, publicVersion: cargoVersion, sourceLabel: "Cargo.toml", isUnreleased };
};

export const verifySiteVersionLinks = (indexHtml, { publicVersion, sourceLabel = "Cargo.toml" }) => {
  const escapedVersion = escapeRegExp(publicVersion);
  const versionTag = `v${publicVersion}`;
  const escapedVersionTag = escapeRegExp(versionTag);

  const versionPillMatch = indexHtml.match(/<span id="version">([^<]+)<\/span>/);
  assert.ok(versionPillMatch, "site/index.html must contain #version");
  assert.equal(
    versionPillMatch[1].trim(),
    versionTag,
    `site/index.html #version must match expected public download version ${versionTag} from ${sourceLabel}`,
  );

  for (const [pattern, label] of [
    [`AudTato-Setup-${escapedVersion}-x64\\.exe`, `AudTato-Setup-${publicVersion}-x64.exe`],
    [
      `AudTato-${escapedVersion}-win64-portable\\.zip`,
      `AudTato-${publicVersion}-win64-portable.zip`,
    ],
    ["SHA256SUMS\\.txt", `${versionTag}/SHA256SUMS.txt`],
    ["audtato\\.exe", `${versionTag}/audtato.exe`],
  ]) {
    assert.match(
      indexHtml,
      new RegExp(`releases/download/${escapedVersionTag}/${pattern}`),
      `site/index.html must reference ${label}`,
    );
  }

  for (const [found] of indexHtml.matchAll(/\d+\.\d+\.\d+/g)) {
    assert.equal(
      found,
      publicVersion,
      `site/index.html must not mention another version (expected ${publicVersion} from ${sourceLabel})`,
    );
  }
};

export const verifyInstallerVersionLinks = (
  { innoIss, installPs1, installerReadme },
  { cargoVersion, publicVersion },
) => {
  const escapedCargoVersion = escapeRegExp(cargoVersion);
  const escapedVersion = escapeRegExp(publicVersion);
  const versionTag = `v${publicVersion}`;
  const escapedVersionTag = escapeRegExp(versionTag);

  assert.match(
    innoIss,
    new RegExp(`#define\\s+MyAppVersion\\s+"${escapedCargoVersion}"`),
    `installer/AudTatoSetup.iss must define MyAppVersion "${cargoVersion}"`,
  );
  assert.match(
    installPs1,
    new RegExp(`DisplayVersion\\s+-Value\\s+'${escapedCargoVersion}'`),
    `installer/install-audtato.ps1 must set DisplayVersion '${cargoVersion}'`,
  );
  assert.match(
    installerReadme,
    new RegExp(`AudTato-Setup-${escapedCargoVersion}-x64\\.exe`),
    `installer/README.md must reference source build AudTato-Setup-${cargoVersion}-x64.exe`,
  );
  assert.match(
    installerReadme,
    new RegExp(`releases/tag/${escapedVersionTag}(?![\\w.-])`),
    `installer/README.md must reference public release tag ${versionTag}`,
  );
  assert.match(
    installerReadme,
    new RegExp(`AudTato-Setup-${escapedVersion}-x64\\.exe`),
    `installer/README.md must reference public download AudTato-Setup-${publicVersion}-x64.exe`,
  );
};

export const verifyReadmeVersionLinks = (rootReadme, { publicVersion }) => {
  const escapedVersion = escapeRegExp(publicVersion);
  const versionTag = `v${publicVersion}`;
  const escapedVersionTag = escapeRegExp(versionTag);

  assert.match(
    rootReadme,
    new RegExp(`badge/release-${escapedVersionTag}-`),
    `README.md release badge must match ${versionTag}`,
  );
  for (const [pattern, label] of [
    [`AudTato-Setup-${escapedVersion}-x64\\.exe`, `AudTato-Setup-${publicVersion}-x64.exe`],
    [
      `AudTato-${escapedVersion}-win64-portable\\.zip`,
      `AudTato-${publicVersion}-win64-portable.zip`,
    ],
    ["audtato\\.exe", `${versionTag}/audtato.exe`],
  ]) {
    assert.match(
      rootReadme,
      new RegExp(`releases/download/${escapedVersionTag}/${pattern}`),
      `README.md must reference ${label}`,
    );
  }
};
