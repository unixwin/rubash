x=b
case "$x$1" in
  a|b?)
    (
      set -m
      (
        {
          for i in 1 2 3; do
            {
              printf '%s\0' "61:$?:$x"
              false
            } 2>out
            echo "fd:$?"
            cat out
            if [[ $x = b* ]]; then continue; fi
            :
          done
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
