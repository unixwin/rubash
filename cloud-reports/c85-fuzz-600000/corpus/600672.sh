x=b
{
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  (
    set -m
    (
      {
        read -r v
        case "$x$1" in
          a*|b*)
            for i in 1 2 3; do
              for j in a b; do
                if [[ $x = b* ]]; then continue 2; fi
                x+=z
                printf '%s\n' "72:$x:$1:$#"
                [[ $x = a* ]]
                x+=a
              done
            done
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
