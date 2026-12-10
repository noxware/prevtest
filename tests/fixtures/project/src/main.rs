fn main() {
    print!("{}", std::fs::read_to_string("number.txt").unwrap());
}
