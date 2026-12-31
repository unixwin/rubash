x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a|b?)
        (
          set -m
          (
            {
              read -r v
              for ((i=1;i<=2;i++)); do
                echo "iter:$?:$i"
                v=$(
                  x+=z
                  printf '%s\n' "11:$x:$i:$j"
                  :
                )
                echo "sub:$?:$v"
                if (( i == 2 )); then break; fi
              done
            } 3>&1 >out 2>&3 <<<"in-$x"
            echo "fd:$?"
            cat out
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
