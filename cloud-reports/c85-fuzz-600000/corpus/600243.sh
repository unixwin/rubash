x=by
(
  set -m
  (
    {
      case "$x$i" in
        a*)
          for i in 1 2 3; do
            if (( i == 2 )); then continue; fi
            outer() {
              local x=$1
              inner() {
                local x=$1
                (( n+=1 ))
                printf '<%s>\n' "18:$x"
                [[ $x = a* ]]
                return 3
              }
              inner a "$x" && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
            x+=a
          done
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
