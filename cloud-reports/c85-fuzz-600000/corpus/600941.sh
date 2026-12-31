x=ab
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
for i in 1 2 3; do
  if [[ $x = b* ]]; then continue; fi
  {
    {
      read -r v
      if ! false; then
        x+=z
        printf '<%s>\n' "27:$x:$1:$#"
        (( n % 2 ))
      else
        echo "no:$x"
      fi
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  :
done
trap - DEBUG
exit "$?"
