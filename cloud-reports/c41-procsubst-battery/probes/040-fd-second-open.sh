take() { head -c2 "$1"; printf /; cat "$1"; }
take <(printf abcde)
