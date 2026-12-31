sip() { read -r -u "${1##*/}" word; echo "sip=$word"; }
sip <(echo mint)
