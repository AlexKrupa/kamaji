.PHONY: check fmt lint band test shell

check: fmt lint band test shell

fmt:
	cargo fmt --check

lint:
	cargo clippy -q --all-targets --locked -- -D warnings

band:
	claude plugin test integrations/claude-code

test:
	./test.sh

shell:
	./standalone.test.sh
