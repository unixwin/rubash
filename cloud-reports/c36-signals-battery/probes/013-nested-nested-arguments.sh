set -- outside
trap 'echo peer-"$1"; set -- modified' WINCH
trap 'set -- inside; kill -WINCH $$; echo back-"$1"' URG
kill -URG $$
echo end-"$1"
