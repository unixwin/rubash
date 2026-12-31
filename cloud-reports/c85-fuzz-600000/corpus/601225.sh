x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
(
  set -m
  (
    {
      {
        read -r v
        for i in 1 2 3; do
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            case "$x" in
              a*|b*)
                x+=z
                printf '%s\0' "56:$x:$i:$j" >&2
                [[ $x = a* ]]
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            x+=a
          done
        done
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      cat out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
