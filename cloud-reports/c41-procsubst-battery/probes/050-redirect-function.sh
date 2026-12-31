flip() { read a b; printf '%s=%s' "$b" "$a"; }
flip < <(echo red blue)
