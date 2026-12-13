//! Copy of stellarisdashboard/parsing/rust_parser/src/parser.rs without the Python conversion.
#![allow(dead_code, unused_imports)]
use std::cmp::min;
use std::collections::{HashMap, HashSet};
use std::fmt::{Display, Formatter};

use nom::branch::alt;
use nom::bytes::complete::{tag, take_while, take_while1};
use nom::bytes::streaming::escaped;
use nom::character::complete::{char, multispace0, multispace1, none_of, one_of, satisfy};
use nom::combinator::{map, map_res, not, opt, peek, recognize};
use nom::error::context;
use nom::IResult;
use nom::multi::{separated_list0, separated_list1};
use nom::number::complete::double;
use nom::sequence::{delimited, preceded, separated_pair, terminated, tuple};


#[derive(Debug, PartialEq)]
pub enum Value<'a> {
    Str(&'a str),
    Int(i64),
    Float(f64),
    List(Vec<Value<'a>>),
    Map(HashMap<&'a str, Value<'a>>),
    Color((&'a str, f64, f64, f64)),
}

impl Display for Value<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Str(s) => write!(f, "{}", s),
            Value::Int(n) => write!(f, "{}", n),
            Value::Float(x) => write!(f, "{}", x),
            Value::List(vec) => write!(f, "[{:?}]", vec),
            Value::Map(hm) => write!(f, "{:?}", hm),
            Value::Color((space, v1, v2, v3)) => write!(f, "{} {{ {} {} {} }}", space, v1, v2, v3),
        }
    }
}


pub fn parse_file<'a>(input: &'a str) -> Result<Value<'a>, &str> {
    match parse_map_inner(input) {
        Ok((remainder, hm)) => {
            if remainder.chars().all(char::is_whitespace) {
                Ok(Value::Map(hm))
            } else {
                Err(remainder)
            }
        }
        _ => Err("Parsing failed")
    }
}

fn parse_value(input: &str) -> IResult<&str, Value> {
    // print!("Parsing next value from: ");
    // debug_str(input);
    alt(
        (
            context("date", map(parse_date_str, Value::Str)),
            context("int", map(parse_int, Value::Int)),
            context("float", map(parse_float, Value::Float)),
            context("str", map(parse_str, Value::Str)),
            context("color", map(parse_color, Value::Color)),
            context("unquoted_str", map(parse_unquoted_str, Value::Str)),
            context("list", map(parse_list, Value::List)),
            context("map", map(parse_map, Value::Map)),
        )
    )(input)
}

fn parse_list(input: &str) -> IResult<&str, Vec<Value>> {
    delimited(
        terminated(tag("{"), multispace0),
        parse_list_inner,
        preceded(multispace0, tag("}")),
    )(input)
}

fn parse_list_inner(input: &str) -> IResult<&str, Vec<Value>> {
    separated_list0(
        multispace1,
        parse_value,
    )(input)
}

fn parse_map(input: &str) -> IResult<&str, HashMap<&str, Value>> {
    delimited(
        preceded(multispace0, tag("{")),
        parse_map_inner,
        preceded(multispace0, tag("}")),
    )(input)
}

fn parse_map_inner(input: &str) -> IResult<&str, HashMap<&str, Value>> {
    let mut handled_nested_list_keys: HashSet<&str> = HashSet::new();
    match parse_map_kv_list(input) {
        Ok((remainder, kv_list)) => {
            let mut hm = HashMap::new();
            for (key, value_option) in kv_list {
                if let Some(value) = value_option {
                let old_value = hm.remove(key);
                match old_value {
                    None => {
                        hm.insert(key, value);
                    }
                    Some(Value::List(mut vec)) => {
                        let value_to_insert = match (value, handled_nested_list_keys.contains(key)) {
                            (Value::List(new_vec), false) => {
                                handled_nested_list_keys.insert(key);
                                Value::List(Vec::from([Value::List(vec), Value::List(new_vec)]))
                            }
                            (value, _) => {
                                vec.push(value);
                                Value::List(vec)
                            }
                        }
                            ;
                        hm.insert(key, value_to_insert);
                    }
                    Some(other_value) => {
                        hm.insert(key, Value::List(vec![other_value, value]));
                    }
                }
            }
            }
            Ok((remainder, hm))
        }
        Err(e) => Err(e),
    }
}

fn parse_map_kv_list(input: &str) -> IResult<&str, Vec<(&str, Option<Value<>>)>> {
    delimited(
        multispace0,
        separated_list1(
            multispace1,
            parse_map_key_value_pair,
        ),
        multispace0,
    )(input)
}

fn parse_map_key_value_pair<'a>(input: &'a str) -> IResult<&str, (&str, Option<Value<'a>>)> {
    separated_pair(
        alt((parse_str, parse_unquoted_str)),
        parse_map_key_value_separator,
        opt(delimited(
            multispace0,
            parse_value,
            // look ahead to make sure this next value isn't actually a key
            // this handles rare scenarios where a key has no value, eg:
            // { no_value_key= some_value_key=value }
            not(peek(parse_map_key_value_separator))
        )),
    )(input)
}

fn parse_map_key_value_separator(input: &str) -> IResult<&str, &str> {
    preceded(multispace0, tag("="))(input)
}

fn parse_date_str(input: &str) -> IResult<&str, &str> {
    recognize(tuple((
        take_while(|c: char| c.is_digit(10)),
        char('.'),
        take_while(|c: char| c.is_digit(10)),
        char('.'),
        take_while(|c: char| c.is_digit(10))
    )))(input)
}

/// A number token, which must not run into more identifier characters (rejects `influence`, `infinity`, `nano`).
fn number_token(input: &str) -> IResult<&str, &str> {
    terminated(
        recognize(double),
        peek(not(satisfy(_is_valid_unquoted_str_char))),
    )(input)
}

fn parse_int(input: &str) -> IResult<&str, i64> {
    preceded(
        multispace0,
        map_res(number_token, |s: &str| s.parse::<i64>()),
    )(input)
}

fn parse_float(input: &str) -> IResult<&str, f64> {
    preceded(
        multispace0,
        map_res(number_token, |s: &str| s.parse::<f64>()),
    )(input)
}

fn parse_str(input: &str) -> IResult<&str, &str> {
    preceded(
        multispace0,
        delimited(tag("\""), escaped(none_of("\"\\"), '\\', one_of("\"\\")), tag("\"")),
    )(input)
}

fn _is_valid_unquoted_str_char(c: char) -> bool {
    !c.is_whitespace() &&
    c != '"' &&
    c != '=' &&
    c != '{' &&
    c != '}' &&
    c != '<' &&
    c != '>' &&
    c != '[' &&
    c != ']' &&
    c != '#' &&
    c != '$' &&
    c != '|'
}

fn parse_unquoted_str(input: &str) -> IResult<&str, &str> {
    preceded(
        multispace0,
        take_while1(_is_valid_unquoted_str_char),
    )(input)
}

fn parse_color(input: &str) -> IResult<&str, (&str, f64, f64, f64)> {
    let (input, color_space) = preceded(multispace0, alt((tag("rgb"), tag("hsv"))))(input)?;
    let (input, _) = preceded(multispace0, tag("{"))(input)?;
    let (input, (v1, v2, v3)) = tuple((parse_float, parse_float, parse_float))(input)?;
    let (input, _) = preceded(multispace0, tag("}"))(input)?;
    Ok((input, (color_space, v1, v2, v3)))
}

#[allow(dead_code)]
pub fn debug_str(input: &str) -> () {
    let prefix: String = input.chars().take(150).collect();
    println!("{:?}", prefix);
    println!("{}", prefix);
}

