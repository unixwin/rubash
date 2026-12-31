x=ab
for i in 1 2 3; do
  for j in a b; do
    echo "iter:$?:$i"
    (
      set -m
      (
        {
          if [[ $x = a* ]]; then
            case "$x$1" in
              a*)
                trap 'echo "EXIT:$?:$x"' EXIT
                x+=z
                printf '%s\n' "60:$x:$1:$#"
                :
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    if [[ $x = b* ]]; then continue 2; fi
  done
done
echo "end:$?:$x"
