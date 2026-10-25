# Standalone checks. These targets do not build, publish, or release the
# package, and they do not run inside the release gate.

.PHONY: content-check
content-check:
	sh scripts/content-standards.sh .
