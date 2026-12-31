x=ab
if (( $# == 0 )); then
  v=$(
    case "$x$i" in
      a|b?)
        for i in 1 2 3; do
          (
            set -m
            (
              {
                read -r v
                (( n+=1 ))
                printf '%s ' "33:$x:$v" >&2
                echo "err:$x" >&2
              } >>out 2>&1 <<<"in-$x"
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              exit "$?"
            ) &
            wait -f %+
            echo "wait:$?"
          )
          if [[ $x = b* ]]; then break; fi
          echo "iter:$?:$i"
        done
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
exit "$?"
