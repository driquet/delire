IMAGE ?= ghcr.io/driquet/delire
# Needs uv. With Zensical installed: make docs ZENSICAL=zensical
ZENSICAL ?= uvx zensical@0.1.7

.PHONY: help build run lint test test-unit test-functional check image binaries docs docs-serve release-notes

help: ## Show this list
	@awk -F ':.*## ' '/^[a-z-]+:.*## / { printf "%-16s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

build: ## Build the release binary, target/release/delire
	cargo build --release --locked

run: ## Run a development server on http://127.0.0.1:8080, with its data in ./data
	DELIRE_PUBLIC_URL=http://127.0.0.1:8080 cargo run -- serve

lint: ## Check the formatting and run clippy
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings

test: ## Run every test
	cargo test

test-unit: ## Run the tests that stay in memory: units, HTTP and OIDC
	cargo test --lib --bins --test http --test oidc

test-functional: ## Run the tests of the real binary
	cargo test --test functional

check: lint test ## Everything CI checks, but for cargo-deny

image: ## Build the Docker image for this machine (IMAGE=name:tag to rename it)
	docker buildx build --tag $(IMAGE) --load .

binaries: ## Build the static Linux binaries, amd64 and arm64, into dist/
	docker buildx build --platform linux/amd64,linux/arm64 --target binary --output dist .

# The version in Cargo.toml.
VERSION = $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

release-notes: ## Print the changelog of the current version, first checking that TAG, if set, names it
	@test "$${TAG:-v$(VERSION)}" = "v$(VERSION)" || \
		{ echo "The tag is $$TAG, but Cargo.toml says $(VERSION)" >&2; exit 1; }
	@awk -v title="## $(VERSION)" '/^## / { on = $$0 == title; next } on { print; if (NF) found = 1 } \
		END { exit !found }' CHANGELOG.md || \
		{ echo "CHANGELOG.md has nothing under \"## $(VERSION)\"" >&2; exit 1; }

docs: ## Build the documentation into site/, failing on any problem
	@odd=$$({ grep -o '"[a-z/-]*\.md"' zensical.toml | tr -d '"'; \
		cd docs && find * -name '*.md'; } | sort | uniq -u); \
		test -z "$$odd" || { echo "Not both in docs/ and in the nav of zensical.toml:" $$odd; exit 1; }
	@grep -qF "délire $(VERSION)<" zensical.toml || \
		{ echo "The copyright in zensical.toml does not name version $(VERSION)"; exit 1; }
	$(ZENSICAL) build --clean --strict

docs-serve: ## Serve the documentation on http://127.0.0.1:8000, reloading on changes
	$(ZENSICAL) serve --dev-addr 127.0.0.1:8000
