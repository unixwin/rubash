trap 'echo caught-$?' USR1
trap 'echo opening-$?; kill -USR1 $$; echo closing' EXIT
exit 12
