# Security policy

## Supported versions

Norse Vecpixel is in alpha. Only the latest alpha release receives fixes.

## Reporting a vulnerability

Please do not open a public issue for a security problem.

1. Preferred: use GitHub's private vulnerability reporting for this repository
   (Security tab, "Report a vulnerability"). That creates a private advisory that only the
   maintainers can see.
2. Alternatively, write to tuxofvalhalla@proton.me. Include the version, what you did, what you
   expected and what happened. If you can, attach a minimal file that triggers the problem.

You will get an answer as soon as the maintainers can look at it. Please allow a reasonable time to
fix the problem before you make it public; we will credit you in the release notes if you wish.

## What counts

The program reads files from untrusted sources (images, SVG, PSD, OpenRaster, RAW, plugins, and
documents of its own format) and talks to a local agent interface. Reports about the following are
especially welcome:

* a crash, hang or unbounded memory use caused by a crafted file;
* a way for a file, a plugin or an agent to read or write outside the folders it was given;
* the update check accepting a release without a valid signature;
* a secret (API key, token) leaking into a file, a log or a request to the wrong host.
