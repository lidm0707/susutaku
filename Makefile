# susutaku local orchestration.
#
# Daily driver (backend on host, NOT in docker):
#   make up          # postgres + web (nginx UI, http://localhost:3334)
#   make backend     # backend on host; models come from the providers you set
#                    # (Local = llama.cpp / LM Studio at SUSUTAKU_LOCAL_MODEL_URL)
#   make mock-model  # fake OpenAI-compatible model server on :8992 for testing
#
# Fully-containerized stacks:
#   make e2e         # postgres + mock-model + backend + web + playwright
#   make e2e-pipe SPEC=approvals  # isolated stack, one spec (see the target)
#   make update      # git pull --ff-only, then make deploy
#
# Everything: make down

COMPOSE := docker compose
MAIN    := -f docker/compose/base.yml
DEMO    := -f docker/compose/demo.yml
DEPLOY  := -f docker/compose/deploy.yml
E2E     := -f docker/compose/playwright-backend.yml
PIPE    := -f docker/compose/playwright-pipe.yml

WEB_PORT     := 3334
BACKEND_PORT := 8991
MODEL_PORT   := 8992

MOCK_IMAGE := susutaku-mock-model

# make update pulls this remote/branch before deploying (override: make update GIT_BRANCH=dev)
GIT_REMOTE := origin
GIT_BRANCH := main

.PHONY: help run up down web db logs backend mock-model e2e e2e-pipe e2e-down clean cover cover-html deploy undeploy update

help:
	@grep -E '^# |^[a-z-]+:' Makefile

# --- daily stack ---------------------------------------------------------

## real-demo: one command — pg + mock-model + backend + web all in docker, open UI
real-demo:
	$(COMPOSE) $(DEMO) up --build -d
	@until curl -sf http://localhost:$(WEB_PORT) >/dev/null; do sleep 1; done
	@open http://localhost:$(WEB_PORT)
	@echo "demo stack up (mock local model). logs: $(COMPOSE) $(DEMO) logs -f"

## deploy: one compose — pg + backend + web(nginx), private, loopback UI only
## the model runs outside: make mock-model, or llama.cpp / LM Studio on the host
deploy:
	$(COMPOSE) $(DEPLOY) up --build -d
	@until curl -sf http://localhost:$(WEB_PORT) >/dev/null; do sleep 1; done
	@echo "up: http://localhost:$(WEB_PORT) (login: owner/owner first run)"

## update: pull the latest code (fast-forward only: stops if local commits diverged), then deploy
update:
	git pull --ff-only $(GIT_REMOTE) $(GIT_BRANCH)
	$(MAKE) deploy

## undeploy: stop the deploy stack (keeps data)
undeploy:
	$(COMPOSE) $(DEPLOY) down

## run: one command — db + web in docker, backend on host (blocking, Ctrl-C to stop)
run:
	$(COMPOSE) $(MAIN) up -d --build postgres web
	@echo "web ui: http://localhost:$(WEB_PORT)  (db + web up, backend starting)"
	cargo run -p backend

## up: start postgres + web ui (http://localhost:3334)
up:
	$(COMPOSE) $(MAIN) up -d --build postgres web
	@echo "web ui: http://localhost:$(WEB_PORT)  (backend: run 'make backend' or 'make mock-model')"

## db: start only postgres (host port 5434)
db:
	$(COMPOSE) $(MAIN) up -d postgres

## web: start only web ui
web:
	$(COMPOSE) $(MAIN) up -d --build web

## adminer: db browser at http://localhost:8081 (server: postgres, user susutaku/susutaku)
adminer:
	$(COMPOSE) $(MAIN) --profile adminer up -d adminer
	@echo "adminer: http://localhost:8081 (system: PostgreSQL, server: postgres, user: susutaku)"

## logs: follow compose logs (daily stack)
logs:
	$(COMPOSE) $(MAIN) logs -f

## backend: run backend on host (point the Local provider at llama.cpp / LM Studio)
backend:
	cargo run -p backend

## mock-model: fake OpenAI-compatible model server on :8992 (no real model needed)
mock-model:
	docker build -f docker/mock/Dockerfile.mock-model -t $(MOCK_IMAGE) .
	docker rm -f susutaku-mock-model 2>/dev/null || true
	docker run -d --name susutaku-mock-model -p $(MODEL_PORT):8992 $(MOCK_IMAGE)
	@echo "mock model: http://localhost:$(MODEL_PORT)"

## sandbox-image: build the default podman sandbox image used by agent jails
sandbox-image:
	podman build -f docker/sandbox/Containerfile \
		--label "susutaku.sandbox.build=$$(cd docker/sandbox && find . -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256 | cut -c1-16)" \
		-t localhost/susutaku-sandbox:latest docker/sandbox

## browser-login: sign in by hand for one agent, inside its own browser profile.
##   make browser-login AGENT=<name>  (needs make sandbox-image; agent idle)
browser-login:
	@test -n "$(AGENT)" || { echo "usage: make browser-login AGENT=<name>"; exit 1; }
	podman run --rm --name susutaku-browser-login -p 127.0.0.1:6080:6080 \
		-v "susutaku-browser-$(shell printf '%s' '$(AGENT)' | tr -c 'A-Za-z0-9_-' '_'):/browser-profile" \
		localhost/susutaku-sandbox:latest browser-login

# --- containerized stacks ------------------------------------------------

## e2e: full stack in docker (pg + mock-model + backend + web + playwright)
e2e:
	$(COMPOSE) $(E2E) up --build -d
	$(COMPOSE) $(E2E) logs -f playwright

## e2e-pipe: isolated stack (own db, nothing published); SPEC = playwright filter
##   make e2e-pipe                 # the stack's default spec (card-run)
##   make e2e-pipe SPEC=approvals  # the approval-rounds spec
##   make e2e-pipe SPEC="approvals card-run"
e2e-pipe:
	$(COMPOSE) $(PIPE) down -v --remove-orphans
	$(COMPOSE) $(PIPE) build backend web mock-model playwright
	$(COMPOSE) $(PIPE) run --rm playwright $(if $(SPEC),$(SPEC),card-run)
	$(COMPOSE) $(PIPE) down -v

## down: stop all stacks (keeps volumes)
down:
	$(COMPOSE) $(DEPLOY) down || true
	$(COMPOSE) $(DEMO) down || true
	$(COMPOSE) $(MAIN) down || true
	$(COMPOSE) $(E2E) down || true
	$(COMPOSE) $(PIPE) down -v || true
	$(COMPOSE) $(MAIN) --profile adminer down || true
	-docker rm -f susutaku-mock-model

## cover: test-coverage summary for the whole workspace (needs cargo-llvm-cov)
cover:
	cargo llvm-cov --workspace --summary-only --hide-instantiations

## cover-html: coverage report at target/llvm-cov/html/index.html
cover-html:
	cargo llvm-cov --workspace --html --hide-instantiations

## clean: also delete postgres volumes (destroys data)
clean: down
	$(COMPOSE) $(DEPLOY) down -v || true
	$(COMPOSE) $(DEMO) down -v || true
	$(COMPOSE) $(MAIN) down -v
	$(COMPOSE) $(E2E) down -v || true
