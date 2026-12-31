x=b
! false && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        read -r v
        for i in 1 2 3; do
          for j in a b; do
            :
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            case "$x" in
              [ab]*)
                x+=z
                printf '<%s>\n' "87:$x" >&2
                (( n % 2 ))
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            trap - RETURN
            if (( i > 1 )); then break 2; fi
          done
        done
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer a b
} || echo "fallback:$?"
