trap 'printf u' URG
trap 'printf W; kill -URG $$; printf w' WINCH
trap 'printf A; kill -WINCH $$; printf a' USR1
kill -USR1 $$
echo .
