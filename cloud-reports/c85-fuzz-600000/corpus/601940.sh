x=b
(
  set -m
  (
    {
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          echo "iter:$?:$i"
          case "$x" in
            a|b?)
              (( n+=1 ))
              printf '%s\n' "21:$x:$1:$#"
              (( n % 2 ))
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if [[ $x = b* ]]; then break 2; fi
        done
      done
    } 2>&1 >out
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
