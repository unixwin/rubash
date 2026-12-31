n=0
trap 'n=$((n+1)); if [ "$n" = 1 ]; then /bin/true & wait $!; fi' CHLD
/bin/true
:
echo first=$n
/bin/true
:
echo second=$n
