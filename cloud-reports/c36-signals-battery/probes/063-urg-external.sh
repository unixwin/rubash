trap 'echo notified-$?' SIGURG
/usr/bin/kill -URG $$
echo post-$?
