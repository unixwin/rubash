trap 'first' HUP
{ trap 'second' TERM; }
trap -p
