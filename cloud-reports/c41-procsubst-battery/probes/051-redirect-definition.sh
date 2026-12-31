draw() { read -r token; echo "$token"; } < <(echo "$shade")
shade=tan; draw
shade=rust; draw
