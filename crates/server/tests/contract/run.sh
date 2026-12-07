#!/usr/bin/env bash
# Rebuilds the fixtures from the Django backend. Needs Docker and the image built from the repo root:
#   docker build -t tabby-web-django:contract .
set -euo pipefail
cd "$(dirname "$0")"
export MSYS_NO_PATHCONV=1

docker compose down -v -t1 >/dev/null 2>&1 || true
docker compose up -d --wait
trap 'docker compose down -v -t1 >/dev/null 2>&1' EXIT

docker compose run --rm -T capture

# The rows the logins above created, as the Rust adopt migration will find them
docker compose exec -T tabby sh -c 'cd /app && /venv/*/bin/python manage.py shell' < dump_social.py \
  > ../fixtures/oauth/social-rows.json
echo "wrote fixtures/oauth/social-rows.json"

docker compose --profile baseline run --rm -T baseline
