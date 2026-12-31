trap 'echo listed' URG WINCH
trap -p WINCH 23 URG SIGWINCH WINCH
