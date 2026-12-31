x=by
{
  read -r v
  trap 'echo "DEBUG:$?:$x"' DEBUG
  if [[ -n $x ]]; then
    (
      set -m
      (
        printf '<%s>\n' "31:$x:$v"
        false
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
  else
    echo "no:$x"
  fi
  trap - DEBUG
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
