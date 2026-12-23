#!/usr/bin/env bash
# Runs Wrangler for the Worker on Linux where it sees this directory and the Cloudflare token,
# and nothing else of the home directory. Needs bubblewrap.
#
#   CLOUDFLARE_API_TOKEN=... web/deploy.sh deploy --var LINK_PUBLIC:<public key>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
node=$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")
# The token goes in as an inherited variable: an argument would show in the process list.
while read -r name; do
	case $name in
	CLOUDFLARE_API_TOKEN | CLOUDFLARE_ACCOUNT_ID | PATH) ;;
	*) unset "$name" 2>/dev/null || true ;;
	esac
done < <(compgen -e)
exec bwrap --unshare-all --share-net --die-with-parent \
	--ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib /lib64 \
	--ro-bind /etc/resolv.conf /etc/resolv.conf --ro-bind /etc/ssl /etc/ssl \
	--ro-bind /etc/ca-certificates /etc/ca-certificates --ro-bind /etc/hosts /etc/hosts \
	--ro-bind /etc/nsswitch.conf /etc/nsswitch.conf \
	--proc /proc --dev /dev --tmpfs /tmp --dir /tmp/home \
	--ro-bind "$node" /node --bind "$here" /work --chdir /work \
	--setenv PATH /node/bin:/usr/bin --setenv HOME /tmp/home \
	--setenv WRANGLER_SEND_METRICS false --setenv CI true \
	node node_modules/wrangler/bin/wrangler.js --config worker/wrangler.jsonc "$@"
