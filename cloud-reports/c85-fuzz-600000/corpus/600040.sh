x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    v=$(
      (
        (
          case "$x" in
            a*)
              {
                read -r v
                trap 'echo "ERR:$?:$x"' ERR
                (( n+=1 ))
                printf '%s\n' "59:$x:$1:$#"
                echo "err:$x" >&2
                trap - ERR
              } >>out 2>&1 <<<"in-$x"
              echo "fd:$?"
              cat out
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer a b
