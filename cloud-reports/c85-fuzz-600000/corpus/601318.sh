x=by
{
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if [[ -n $x ]]; then
      (
        set -m
        (
          case "$x" in
            a*)
              (( n+=1 ))
              printf '%s\0' "62:$x:$i:$j" >&2
              (( n % 2 ))
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait -f %+
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    if (( i == 2 )); then break; fi
    :
  done
} >out 2>&1
echo "fd:$?"
cat out
