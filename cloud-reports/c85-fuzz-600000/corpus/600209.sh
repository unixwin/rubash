x=a
{
  read -r v
  {
    (
      (
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            case "$x$1" in
              a*|b*)
                x+=z
                printf '%s\n' "31:$x:$i:$j" >&2
                false
              ;;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            echo "iter:$?:$i"
          done
        done
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
