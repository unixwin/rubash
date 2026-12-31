trap 'echo edge' URG CHLD WINCH
trap '' INT
trap ':' ERR EXIT
trap -p
