trap 'old' TERM
(trap -P TERM; trap -l >/dev/null; trap; trap -p TERM)
