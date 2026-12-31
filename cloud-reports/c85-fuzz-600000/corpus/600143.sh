x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    v=$(
      case "$x" in
        a*)
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              echo "iter:$?:$i"
              printf '<%s>\n' "1:$?:$x"
              [[ $x = a* ]]
              if (( i == 2 )); then break 2; fi
            done
          done
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
    return 0
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer a b
