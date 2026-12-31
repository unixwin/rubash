x=ax
! false && {
  (
    (
      for ((i=1;i<=3;i++)); do
        case "$x" in
          a*|b*)
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                {
                  read -r v
                  printf '%s\0' "82:$x:$i:$j"
                  :
                } >>out 2>&1 <<<"in-$x"
                echo "fd:$?"
                while IFS= read -r v; do echo "file:$v"; done <out
                return 3
              }
              inner "$x" next || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer a b
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        if (( i > 1 )); then break; fi
        :
      done
      exit 3
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
