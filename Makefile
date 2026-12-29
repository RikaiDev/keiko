.PHONY: quality
quality:
	sh scripts/quality.sh

.PHONY: content-check
content-check:
	sh scripts/content-standards.sh .

.PHONY: install-checked
install-checked: quality
	sh scripts/install-checked.sh
