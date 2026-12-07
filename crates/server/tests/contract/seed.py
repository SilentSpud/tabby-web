# Fed to `manage.py shell` before gunicorn starts. Fixed tokens and ids keep the fixtures stable.
import os

from tabby.app.models import Config, Gateway, User

ALICE_TOKEN = "a1" * 64
BOB_TOKEN = "b0" * 64

alice = User.objects.create(username="alice", email="alice@example.test", config_sync_token=ALICE_TOKEN)
bob = User.objects.create(username="bob", email="bob@example.test", config_sync_token=BOB_TOKEN)

main = Config.objects.create(user=alice, name="Alice main", content='{"theme": "dark"}', last_used_with_version="1.0.187-nightly.1")
Config.objects.create(user=alice, name="Alice spare", content="{}")
Config.objects.create(user=bob, name="Bob main", content='{"secret": "bob"}')

alice.active_config = main
alice.save()

for host in filter(None, os.environ.get("SEED_GATEWAYS", "").split(",")):
    Gateway.objects.create(host=host, port=1234, admin_port=1235, enabled=True, secure=True)
