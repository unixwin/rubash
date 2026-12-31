x=ab
case "$x$1" in
  a*|b*)
    {
      if ! false; then
        (
          (
            for i in 1 2 3; do
              for j in a b; do
                :
                x+=z
                printf '%s\n' "62:$x:$i:$j"
                [[ $x = a* ]]
                if [[ $x = b* ]]; then break 2; fi
              done
            done
          ) &
          wait
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
    } >>out 2>&1
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
