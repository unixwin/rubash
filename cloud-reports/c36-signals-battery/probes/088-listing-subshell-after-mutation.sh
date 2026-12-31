trap 'echo one' URG
( trap 'echo two' WINCH; trap -p URG WINCH )
echo parent
trap -p WINCH URG
