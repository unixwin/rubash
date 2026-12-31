x=b
{
  [[ -n $x ]] && {
    (
      set -m
      (
        for i in 1 2 3; do
          for j in a b; do
            if [[ $x = b* ]]; then break 2; fi
            x+=z
            printf '<%s>\n' "37:$x"
            :
            :
          done
        done
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
  } || echo "fallback:$?"
} 2>&1 >out
echo "fd:$?"
cat out
exit "$?"
