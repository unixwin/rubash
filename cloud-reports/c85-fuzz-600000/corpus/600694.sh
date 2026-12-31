x=ax
v=$(
  (
    (
      for i in 1 2 3; do
        echo "iter:$?:$i"
        case "$x$i" in
          a*)
            {
              printf '%s\n' "82:$x:$v"
              :
            } 3>&1 >out 2>&3
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        if [[ $x = b* ]]; then break; fi
      done
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
