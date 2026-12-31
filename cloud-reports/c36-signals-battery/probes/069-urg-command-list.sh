trap 'printf A' URG
kill -URG $$ && printf B || printf C
echo .
