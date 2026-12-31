shopt -u extglob
for v in east west eastwest '@(east|west)'
do
    [[ $v == @(east|west) ]]
    printf '%s' "$?"
done
printf '\n'
