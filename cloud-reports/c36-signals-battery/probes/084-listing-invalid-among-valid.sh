trap ':' WINCH URG
trap -p WINCH NO_SUCH_SIGNAL URG
echo listing-$?
