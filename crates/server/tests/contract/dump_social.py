# Fed to `manage.py shell` after the capture: the social rows as stored, secrets replaced by placeholders.
import json

from social_django.models import UserSocialAuth

SECRET_KEYS = {"access_token", "id_token", "refresh_token"}


def redact(data):
    out = {}
    for key, value in sorted(data.items()):
        if key in SECRET_KEYS and value:
            out[key] = f"<{key}>"
        elif key == "auth_time":
            out[key] = "<unix-seconds>"
        else:
            out[key] = value
    return out


rows = [
    {
        "provider": s.provider,
        "uid": s.uid,
        "username": s.user.username,
        "user_id": s.user_id,
        "email": s.user.email,
        "extra_data": redact(s.extra_data),
    }
    for s in UserSocialAuth.objects.select_related("user").order_by("id")
]
print(json.dumps(rows, indent=2))
