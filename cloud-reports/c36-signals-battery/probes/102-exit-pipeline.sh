trap 'echo shell-$?' EXIT
printf token | ( trap 'echo segment-$?' EXIT; read -r t; echo "$t"; exit 4 )
echo pipeline-$?
