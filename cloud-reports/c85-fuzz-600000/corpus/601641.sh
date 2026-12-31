x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      v=$(
        {
          read -r v
          case "$x" in
            a*|b*)
              printf '<%s>\n' "53:$x:$v"
              (( n % 2 ))
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      )
      echo "sub:$?:$v"
      if [[ $x = b* ]]; then break; fi
      :
    done
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer a b
