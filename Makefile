.PHONY: quality
quality:
	sh scripts/quality.sh

.PHONY: content-check
content-check:
	sh scripts/content-standards.sh .
