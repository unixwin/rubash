cat <(stamp() { local s=$1; printf '<%s>' "$s"; }; stamp clay; stamp slate)
