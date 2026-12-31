# Test whether -R follows a second link
thing=7
declare -n alias2=thing alias3=alias2
for key in thing alias2 alias3; do
  [[ -R $key ]]
  echo "$key=$?"
done
