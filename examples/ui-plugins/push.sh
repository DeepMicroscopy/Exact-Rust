#!/bin/sh
# Uploads a plugin folder (plugin.json + main.js) to a team of an Exact server. Needs a team admin and EXACT_UI_PLUGINS=1 on the server.
#   EXACT_URL=https://exact.example.org EXACT_USER=me EXACT_PASSWORD=... ./push.sh cle-motion-arrow <team-id>
# The password is taken from the environment so that it does not show up in the process list.
set -eu
dir="${1:?plugin folder}"; team="${2:?team id}"
: "${EXACT_URL:?}" "${EXACT_USER:?}" "${EXACT_PASSWORD:?}"
jar=$(mktemp); trap 'rm -f "$jar"' EXIT
login=$(python3 -c 'import json,os;print(json.dumps({"username":os.environ["EXACT_USER"],"password":os.environ["EXACT_PASSWORD"]}))')
csrf=$(curl -fsS -c "$jar" -H 'content-type: application/json' -d "$login" "$EXACT_URL/api/v2/auth/login" | python3 -c 'import sys,json;print(json.load(sys.stdin)["csrf_token"])')
python3 -c 'import json,sys;print(json.dumps({"manifest":json.load(open(sys.argv[1]+"/plugin.json")),"code":open(sys.argv[1]+"/main.js").read()}))' "$dir" |
  curl -fsS -b "$jar" -X PUT -H "x-csrf-token: $csrf" -H 'content-type: application/json' --data-binary @- "$EXACT_URL/api/v2/teams/$team/ui-plugins" | python3 -c 'import sys,json;d=json.load(sys.stdin);print("uploaded",d["name"],d["version"],d["sha256"][:12])'
