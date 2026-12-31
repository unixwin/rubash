x=ax
(
  (
    {
      read -r v
      if [[ $x = a* ]]; then
        for i in 1 2 3; do
          case "$x$i" in
            a*|b*)
              v=$(
                x+=z
                printf '%s\n' "26:$x:$v"
                [[ $x = a* ]]
              )
              echo "sub:$?:$v"
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if [[ $x = b* ]]; then continue; fi
          echo "iter:$?:$i"
        done
      else
        echo "no:$x"
      fi
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
