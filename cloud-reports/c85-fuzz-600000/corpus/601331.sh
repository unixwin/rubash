x=ax
{
  read -r v
  (
    (
      set -o pipefail
      {
        printf '<%s>\n' "92:$?:$x"
        (( n % 2 ))
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
