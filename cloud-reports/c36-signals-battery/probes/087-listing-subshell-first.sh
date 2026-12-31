trap 'echo live' WINCH
( trap -p WINCH )
echo parent
trap -p WINCH
