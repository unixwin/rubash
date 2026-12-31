x=ab
case "$x" in
  a*)
    if ! false; then
      for i in 1 2 3; do
        for j in a b; do
          trap 'echo "EXIT:$?:$x"' EXIT
          (
            (
              {
                x+=z
                printf '<%s>\n' "29:$?:$x"
                (( n % 2 ))
              } >>out 2>&1
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            ) &
            wait "$!"
            echo "wait:$?"
          )
          if [[ $x = b* ]]; then continue 2; fi
          echo "iter:$?:$i"
        done
      done
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
