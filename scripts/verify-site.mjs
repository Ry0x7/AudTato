import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "..");

const readRepoFile = (relPath) =>
  fs.readFileSync(path.join(repoRoot, relPath), "utf8");

// ============================================================================
// 1. GitHub Pages Workflow Regression Checks
// ============================================================================

const pagesYml = readRepoFile(".github/workflows/pages.yml");
const jobsIdx = pagesYml.search(/^jobs:\s*$/m);
assert.ok(jobsIdx !== -1, "pages.yml must declare a jobs block");

const jobsSection = pagesYml.slice(jobsIdx);
const buildMatch = jobsSection.match(/^  build:\s*\r?\n([\s\S]*?)(?=^  deploy:\s*\r?\n)/m);
const deployMatch = jobsSection.match(/^  deploy:\s*\r?\n([\s\S]*)$/m);

assert.ok(buildMatch, "pages.yml must define a separate 'build' job before 'deploy'");
assert.ok(deployMatch, "pages.yml must define a 'deploy' job");

const buildBlock = buildMatch[1];
const deployBlock = deployMatch[1];

assert.match(deployBlock, /^\s*needs:\s*build\b/m, "deploy job must depend on build via 'needs: build'");
assert.match(buildBlock, /uses:\s*actions\/checkout@v7\b/, "build job must use actions/checkout@v7");
assert.match(buildBlock, /run:\s*node\s+scripts\/verify-site\.mjs\b/, "build job must run node scripts/verify-site.mjs");
assert.match(buildBlock, /uses:\s*actions\/configure-pages@v6\b/, "build job must use actions/configure-pages@v6");
assert.match(buildBlock, /uses:\s*actions\/upload-pages-artifact@v5\b/, "build job must use actions/upload-pages-artifact@v5");
assert.match(buildBlock, /\bpath:\s*site\b/, "upload-pages-artifact must upload 'site'");
assert.match(buildBlock, /\binclude-hidden-files:\s*true\b/, "upload-pages-artifact must preserve dotfiles like .nojekyll");
assert.doesNotMatch(buildBlock, /actions\/deploy-pages/, "build job must not call deploy-pages");

assert.match(deployBlock, /uses:\s*actions\/deploy-pages@v5\b/, "deploy job must use actions/deploy-pages@v5");
assert.doesNotMatch(deployBlock, /actions\/upload-pages-artifact/, "deploy job must not upload a duplicate pages artifact");

assert.doesNotMatch(
  pagesYml,
  /actions\/(?:checkout|configure-pages|upload-pages-artifact|deploy-pages)@v[34]\b/,
  "pages.yml must not use deprecated v3/v4 Pages or checkout actions",
);

assert.ok(fs.existsSync(path.join(repoRoot, "site/.nojekyll")), "site/.nojekyll must exist");

// ============================================================================
// 2. Website: version, download links, local files
// ============================================================================

const cargoToml = readRepoFile("Cargo.toml");
const cargoVersionMatch = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
assert.ok(cargoVersionMatch, "Cargo.toml must declare package version");
const cargoVersion = cargoVersionMatch[1];
const escapedVersion = cargoVersion.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const versionTag = `v${cargoVersion}`;

const indexHtml = readRepoFile("site/index.html");

const versionPillMatch = indexHtml.match(/<span id="version">([^<]+)<\/span>/);
assert.ok(versionPillMatch, "site/index.html must contain #version");
assert.equal(
  versionPillMatch[1].trim(),
  versionTag,
  `site/index.html #version must match Cargo.toml version (${versionTag})`,
);

assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/AudTato-Setup-${escapedVersion}-x64\\.exe`,
  ),
  `site/index.html must reference AudTato-Setup-${cargoVersion}-x64.exe`,
);
assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/AudTato-${escapedVersion}-win64-portable\\.zip`,
  ),
  `site/index.html must reference AudTato-${cargoVersion}-win64-portable.zip`,
);
assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/SHA256SUMS\\.txt`,
  ),
  `site/index.html must reference ${versionTag}/SHA256SUMS.txt`,
);
assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/audtato\\.exe`,
  ),
  `site/index.html must reference ${versionTag}/audtato.exe`,
);

for (const [found] of indexHtml.matchAll(/\d+\.\d+\.\d+/g)) {
  assert.equal(found, cargoVersion, "site/index.html must not mention another version");
}
for (const url of ["https://github.com/sponsors/Ry0x7", "https://ko-fi.com/ry0x7"]) {
  assert.ok(indexHtml.includes(`href="${url}"`), `site/index.html must link to ${url}`);
}
// Browsers can keep an old file after a deploy, so its address must change with its content.
for (const file of ["styles.css", "scene.js"]) {
  const content = readRepoFile(`site/${file}`).replaceAll("\r\n", "\n");
  const hash = createHash("sha256").update(content).digest("hex").slice(0, 8);
  assert.ok(
    indexHtml.includes(`"./${file}?v=${hash}"`),
    `site/${file} changed: set its address in site/index.html to ./${file}?v=${hash}`,
  );
  for (const [, asset] of content.matchAll(/"\.\/(assets\/[^"]+)"/g)) {
    assert.ok(fs.existsSync(path.join(repoRoot, "site", asset)), `site/${asset} is missing`);
  }
}
// The theme swatches show the app's own colors and pictures.
const themeColors = readRepoFile("src/ui/design/theme.rs").toLowerCase();
const themeRows = [...indexHtml.matchAll(/^ +\["([^"]+)", ("#.+)\],$/gm)];
assert.equal(themeRows.length, 17, "site/index.html must list the app's 17 themes");
for (const [n, [, name, colors]] of themeRows.entries()) {
  for (const [, color] of colors.matchAll(/#(\w{6})/g)) {
    assert.ok(themeColors.includes(`0x${color}`), `theme.rs has no #${color}, which the website uses for ${name}`);
  }
  const picture = `site/assets/themes/${name.toLowerCase().replace("é", "e").replace(" ", "-")}.webp`;
  assert.ok(n === 0 || fs.existsSync(path.join(repoRoot, picture)), `${picture} is missing`);
}
for (const [, file] of indexHtml.matchAll(/(?:href|src)="\.\/([^"?]+)[^"]*"/g)) {
  assert.ok(fs.existsSync(path.join(repoRoot, "site", file)), `site/${file} is missing`);
}
for (const [, id] of indexHtml.matchAll(/(?:href="#|\bfor=")([^"]+)"/g)) {
  assert.ok(indexHtml.includes(`id="${id}"`), `site/index.html has no #${id}`);
}

const ogCardPath = path.join(repoRoot, "site/assets/og-card.png");
assert.ok(fs.existsSync(ogCardPath), "site/assets/og-card.png must exist");
const ogCard = fs.readFileSync(ogCardPath);
assert.equal(ogCard.readUInt32BE(16), 1200, "site/assets/og-card.png must be 1200 px wide");
assert.equal(ogCard.readUInt32BE(20), 630, "site/assets/og-card.png must be 630 px tall");
for (const tag of [
  /<meta\s+property="og:image"\s+content="https:\/\/[^"]+\/assets\/og-card\.png"/,
  /<meta\s+property="og:image:width"\s+content="1200"/,
  /<meta\s+property="og:image:height"\s+content="630"/,
  /<meta\s+name="twitter:card"\s+content="summary_large_image"/,
  /<meta\s+name="twitter:image"\s+content="https:\/\/[^"]+\/assets\/og-card\.png"/,
]) {
  assert.match(indexHtml, tag, `site/index.html must contain ${tag}`);
}

const innoIss = readRepoFile("installer/AudTatoSetup.iss");
assert.match(
  innoIss,
  new RegExp(`#define\\s+MyAppVersion\\s+"${escapedVersion}"`),
  `installer/AudTatoSetup.iss must define MyAppVersion "${cargoVersion}"`,
);

const installPs1 = readRepoFile("installer/install-audtato.ps1");
assert.match(
  installPs1,
  new RegExp(`DisplayVersion\\s+-Value\\s+'${escapedVersion}'`),
  `installer/install-audtato.ps1 must set DisplayVersion '${cargoVersion}'`,
);

const installerReadme = readRepoFile("installer/README.md");
assert.match(
  installerReadme,
  new RegExp(`AudTato-Setup-${escapedVersion}-x64\\.exe`),
  `installer/README.md must reference AudTato-Setup-${cargoVersion}-x64.exe`,
);

const rootReadme = readRepoFile("README.md");
assert.match(
  rootReadme,
  new RegExp(`badge/release-v${escapedVersion}-`),
  `README.md release badge must match ${versionTag}`,
);
assert.match(
  rootReadme,
  new RegExp(`releases/download/v${escapedVersion}/AudTato-Setup-${escapedVersion}-x64\\.exe`),
  `README.md must reference AudTato-Setup-${cargoVersion}-x64.exe`,
);
assert.match(
  rootReadme,
  new RegExp(`releases/download/v${escapedVersion}/AudTato-${escapedVersion}-win64-portable\\.zip`),
  `README.md must reference AudTato-${cargoVersion}-win64-portable.zip`,
);

const fundingYml = readRepoFile(".github/FUNDING.yml");
assert.match(fundingYml, /github:\s*\[?\s*Ry0x7\s*\]?/i, ".github/FUNDING.yml must include github: [Ry0x7]");
assert.match(fundingYml, /ko_fi:\s*ry0x7\b/i, ".github/FUNDING.yml must include ko_fi: ry0x7");

// ============================================================================
// 3. Public Docs Link & Repo Hygiene Checks
// ============================================================================

const docs = [
  "README.md",
  "ROADMAP.md",
  "docs/ARCHITECTURE.md",
  "CONTRIBUTING.md",
  "SECURITY.md",
  "installer/README.md",
];
const missingLinks = [];
for (const doc of docs) {
  const fullDoc = path.join(repoRoot, doc);
  const dir = path.dirname(fullDoc);
  const text = fs.readFileSync(fullDoc, "utf8");
  assert.doesNotMatch(
    text,
    /HANDOFF\.md|docs\/REA_/,
    `${doc} must not link to git-ignored HANDOFF.md or REA docs`,
  );
  const re =
    /\[[^\]]+\]\((\.[^)]+|docs\/[^)]+|installer\/[^)]+|drivers\/[^)]+|LICENSE|ROADMAP\.md|README\.md|CONTRIBUTING\.md|SECURITY\.md)\)/g;
  let m;
  while ((m = re.exec(text)) !== null) {
    const rel = m[1].split("#")[0];
    const resolved = path.resolve(dir, rel);
    if (!fs.existsSync(resolved)) {
      missingLinks.push({ doc, target: m[1], resolved });
    }
  }
}
assert.equal(
  missingLinks.length,
  0,
  `Broken relative doc links found: ${JSON.stringify(missingLinks, null, 2)}`,
);

console.log("VERIFY_SITE_ALL_CHECKS_PASSED");
